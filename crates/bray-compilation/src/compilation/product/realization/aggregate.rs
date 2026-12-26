use std::collections::BTreeMap;
use std::num::NonZeroU64;

use bray_codegen::{
    CodegenCallableSignature, CodegenFieldLayout, CodegenTarget, CodegenTypeKind, CodegenTypeMapping,
    CodegenUnionVariantLayout, CodegenUnusedPatterns, TargetAddressSpaceKind,
};
use bray_compiler_known::{CompilerKnownDeclarationKey, RepresentationRole};
use bray_symbols::{
    BorrowKind, GenericSubstitutionId, IntegerConstant, NamedTypeSymbolId, StructSymbolId, TypeData, TypeId,
};
use bray_target::{TargetAtomicRepresentation, TargetLayoutContract, TargetValueLayout};

use super::super::super::CodegenPreparationError;
use super::super::super::Compilation;
use super::super::super::substitution::named_type;
use super::support::{
    align_to, atomic_representation_for_type, atomic_storage_is_padding_free, ensure_target_alignment,
    packed_alignment, pointer_mapping, signature_types, sized_layout, target_layout_contract,
};
use super::types::CodegenTypeRealization;
use crate::compilation::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(super) fn codegen_union_type(
        &self,
        ty: TypeId,
        union: bray_symbols::UnionSymbolId,
        substitution: GenericSubstitutionId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        let representation = self.declared_type_representation_with_cancellation(
            NamedTypeSymbolId::Union(union),
            realization.cancellation,
        )?;

        let bray_symbols::DeclaredStorageShape::Union(storage) = representation.value().storage() else {
            panic!("checked native UnresolvedType contract failed: {:?}", ty);
        };

        let tag = representation.value().union_tag_type();

        if let Some(tag) = tag {
            self.codegen_type(tag, realization)?;
        }

        let tag_layout = tag.map(|tag| sized_layout(realization.mappings, tag)).transpose()?;

        let packing = representation.value().packing().and_then(NonZeroU64::new);

        let tag_alignment = tag_layout
            .map(|layout| packed_alignment(layout.alignment(), packing))
            .unwrap_or(NonZeroU64::MIN);

        let mut payload_alignment = NonZeroU64::MIN;
        let mut payload_size = 0_u64;
        let mut variants = Vec::with_capacity(storage.len());

        for variant in storage.iter() {
            let mut offset = 0_u64;
            let mut alignment = NonZeroU64::MIN;
            let mut fields = Vec::with_capacity(variant.members().len());

            for field in variant.members() {
                let field_ty = self.resolve_codegen_type(field.ty(), substitution, realization.cancellation)?;

                self.codegen_type(field_ty, realization)?;

                let field_layout = sized_layout(realization.mappings, field_ty)?;

                let field_alignment = packed_alignment(field_layout.alignment(), packing);

                alignment = alignment.max(field_alignment);

                offset = align_to(offset, field_alignment).ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

                let layout = CodegenFieldLayout::new(
                    field.field().map(bray_ir::MirFieldReference::UnionPayload),
                    field_ty,
                    offset,
                );

                fields.push(if field_alignment < field_layout.alignment() {
                    layout.packed()
                } else {
                    layout
                });

                offset = offset
                    .checked_add(field_layout.size())
                    .ok_or(CodegenPreparationError::LayoutOverflow(ty))?;
            }

            let size = align_to(offset, alignment).ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

            payload_alignment = payload_alignment.max(alignment);
            payload_size = payload_size.max(size);
            variants.push((variant.variant(), fields));
        }

        let payload_offset = align_to(tag_layout.map_or(0, TargetValueLayout::size), payload_alignment)
            .ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

        let variants = variants
            .into_iter()
            .map(|(variant, fields)| {
                let fields = fields
                    .into_iter()
                    .map(|field| {
                        let offset = payload_offset
                            .checked_add(field.offset_bytes())
                            .ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

                        Ok(field.at_offset(offset))
                    })
                    .collect::<Result<Vec<_>, CodegenPreparationError>>()?;

                // Representation binding_context are shared. Codegen realization.mappings own exact tag magnitudes.
                if representation.value().is_tagless_union() {
                    Ok(CodegenUnionVariantLayout::untagged(variant, fields))
                } else {
                    let tag = representation
                        .value()
                        .union_tags()
                        .iter()
                        .find(|tag| tag.variant() == variant)
                        .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", ty));

                    Ok(CodegenUnionVariantLayout::new(variant, tag.value().clone(), fields))
                }
            })
            .collect::<Result<Vec<_>, CodegenPreparationError>>()?;

        let unused = tag
            .filter(|_| packing.is_none())
            .and_then(|tag| unused_tags(&realization.mappings[&tag], &variants));

        let mut alignment = tag_alignment.max(payload_alignment);

        if let Some(requested) = representation.value().alignment().and_then(NonZeroU64::new) {
            alignment = alignment.max(requested);
        }

        ensure_target_alignment(ty, alignment, realization.target)?;

        let size = payload_offset
            .checked_add(payload_size)
            .and_then(|size| align_to(size, alignment))
            .ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

        Ok(CodegenTypeMapping::new(
            ty,
            TargetValueLayout::new(size, alignment, target_layout_contract(representation.value().layout())),
            match tag {
                Some(tag) => CodegenTypeKind::union(tag, variants),
                None => CodegenTypeKind::untagged_union(variants),
            },
        )
        .with_unused_patterns(unused))
    }

    pub(super) fn codegen_indirection_type(
        &self,
        ty: TypeId,
        pointee: TypeId,
        borrow: Option<BorrowKind>,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let pointee_data = values.type_data(pointee);

        // Every borrow and every box has an address.
        let address = pointer_mapping(ty, pointee, realization.target, TargetAddressSpaceKind::Default)
            .with_unused_patterns(Some(CodegenUnusedPatterns::NULL));

        let fields = match pointee_data {
            TypeData::Named { definition, .. }
                if super::super::super::foreign::compiler_known_representation(self, *definition)
                    == Some(RepresentationRole::String) =>
            {
                self.codegen_type(pointee, realization)?;

                return Ok(address);
            }
            TypeData::Slice(element) => {
                self.codegen_type(pointee, realization)?;

                let data = self.indirection_metadata_pointer(*element, borrow.unwrap_or(BorrowKind::Mutable))?;

                let length = self.compiler_known_type(RepresentationRole::ScalarUsize)?;

                vec![data, length]
            }
            TypeData::TraitView(_) => {
                self.codegen_type(pointee, realization)?;

                let metadata = self.compiler_known_type(RepresentationRole::ScalarUsize)?;

                let pointer = self.indirection_metadata_pointer(metadata, BorrowKind::Shared)?;

                vec![pointer, pointer]
            }
            _ => {
                return Ok(address);
            }
        };

        let mapping = self.codegen_aggregate_type(
            ty,
            fields.into_iter().map(|field| (None, field)),
            TargetLayoutContract::Default,
            None,
            None,
            realization,
        )?;

        Ok(if matches!(pointee_data, TypeData::Slice(_)) {
            with_unused_lengths(mapping, realization.target)
        } else {
            mapping
        })
    }

    pub(super) fn codegen_generator_type(
        &self,
        ty: TypeId,
        element: TypeId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        self.codegen_type(element, realization)?;

        if realization
            .mappings
            .get(&element)
            .is_none_or(|mapping| mapping.layout().is_none())
        {
            panic!("checked native UnsizedTypeByValue contract failed: {:?}", element);
        }

        // A generator has the layout of a raw buffer, whose memory operations it uses: it holds its elements in an owned
        // pointer, then its capacity and its initialized count.
        let key = CompilerKnownDeclarationKey::try_new("OwnedPointer").expect("the owned pointer has a catalog key");

        let owner = self
            .available_compiler_known_symbols()
            .unary_struct_type(self.semantic_value_store()?, &key, element)
            .map_err(FactQueryError::SemanticValueStore)?
            .expect("a generator holds its elements in the compiler-known owned pointer");

        let length = self.compiler_known_type(RepresentationRole::ScalarUsize)?;

        self.codegen_aggregate_type(
            ty,
            [owner, length, length].into_iter().map(|field| (None, field)),
            TargetLayoutContract::Default,
            None,
            None,
            realization,
        )
    }

    pub(super) fn codegen_nullable_type(
        &self,
        ty: TypeId,
        element: TypeId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        self.codegen_type(element, realization)?;

        let mapping = &realization.mappings[&element];

        if let Some(patterns) = mapping.unused_patterns() {
            let (absent, rest) = patterns.split_first();

            let layout = mapping
                .layout()
                .unwrap_or_else(|| panic!("checked native UnsizedTypeByValue contract failed: {element:?}"));

            return Ok(CodegenTypeMapping::new(
                ty,
                TargetValueLayout::new(layout.size(), layout.alignment(), TargetLayoutContract::Default),
                CodegenTypeKind::Nullable { element, absent },
            )
            .with_unused_patterns(rest));
        }

        let present = self.compiler_known_type(RepresentationRole::ScalarBool)?;

        self.codegen_aggregate_type(
            ty,
            [(None, present), (None, element)],
            TargetLayoutContract::Default,
            None,
            None,
            realization,
        )
    }

    pub(super) fn codegen_string_type(
        &self,
        ty: TypeId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        let byte = self.compiler_known_type(RepresentationRole::ScalarU8)?;
        let data = self.indirection_metadata_pointer(byte, BorrowKind::Shared)?;
        let owner = data;
        let length = self.compiler_known_type(RepresentationRole::ScalarUsize)?;

        self.codegen_aggregate_type(
            ty,
            [(None, data), (None, owner), (None, length)],
            TargetLayoutContract::Default,
            None,
            None,
            realization,
        )
        .map(|mapping| {
            with_unused_lengths(mapping, realization.target)
                .with_behavior(Some(bray_codegen::CodegenTypeBehavior::String))
        })
    }

    pub(in crate::compilation) fn compiler_known_type(
        &self,
        role: RepresentationRole,
    ) -> Result<TypeId, FactQueryError> {
        let definition = self
            .available_compiler_known_symbols()
            .representation_symbol::<StructSymbolId>(role)
            .ok_or_else(|| {
                ProductQueryFailure::missing(
                    ProductQueryContext::CompilerKnownRepresentation(role),
                    ProductDataKind::CompilerKnownRepresentation,
                )
            })?;

        named_type(self.semantic_value_store()?, NamedTypeSymbolId::Struct(definition))
    }

    pub(super) fn indirection_metadata_pointer(
        &self,
        target: TypeId,
        kind: BorrowKind,
    ) -> Result<TypeId, FactQueryError> {
        self.semantic_value_store()?
            .intern_type(TypeData::Borrow { kind, target })
            .map_err(FactQueryError::SemanticValueStore)
    }

    pub(super) fn codegen_aggregate_type(
        &self,
        ty: TypeId,
        fields: impl IntoIterator<Item = (Option<bray_ir::MirFieldReference>, TypeId)>,
        contract: TargetLayoutContract,
        requested_alignment: Option<u64>,
        packing: Option<u64>,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        let mut offset = 0_u64;
        let mut alignment = NonZeroU64::MIN;
        let mut layouts = Vec::new();
        let mut unused = None::<CodegenUnusedPatterns>;
        let packing = packing.and_then(NonZeroU64::new);

        for (reference, field) in fields {
            self.codegen_type(field, realization)?;

            let field_mapping = &realization.mappings[&field];

            let field_layout = field_mapping
                .layout()
                .unwrap_or_else(|| panic!("checked native UnsizedTypeByValue contract failed: {:?}", field));

            let field_alignment = packed_alignment(field_layout.alignment(), packing);

            alignment = alignment.max(field_alignment);

            offset = align_to(offset, field_alignment).ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

            let layout = CodegenFieldLayout::new(reference, field, offset);

            if field_alignment < field_layout.alignment() {
                layouts.push(layout.packed());
            } else {
                layouts.push(layout);

                if let Some(patterns) = field_mapping.unused_patterns()
                    && unused.is_none_or(|unused| unused.count() < patterns.count())
                {
                    unused = Some(patterns.inside(offset));
                }
            }

            offset = offset
                .checked_add(field_layout.size())
                .ok_or(CodegenPreparationError::LayoutOverflow(ty))?;
        }

        if let Some(requested) = requested_alignment.and_then(NonZeroU64::new) {
            alignment = alignment.max(requested);
        }

        ensure_target_alignment(ty, alignment, realization.target)?;

        let size = align_to(offset, alignment).ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

        Ok(CodegenTypeMapping::new(
            ty,
            TargetValueLayout::new(size, alignment, contract),
            CodegenTypeKind::aggregate(layouts),
        )
        .with_unused_patterns(unused))
    }

    pub(super) fn codegen_flexible_aggregate_type(
        &self,
        ty: TypeId,
        fields: &[(Option<bray_ir::MirFieldReference>, TypeId)],
        element: TypeId,
        contract: TargetLayoutContract,
        requested_alignment: Option<u64>,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        let mut offset = 0_u64;
        let mut alignment = NonZeroU64::MIN;
        let mut layouts = Vec::with_capacity(fields.len());

        for (reference, field) in fields {
            self.codegen_type(*field, realization)?;

            let field_layout = sized_layout(realization.mappings, *field)?;

            alignment = alignment.max(field_layout.alignment());

            offset = align_to(offset, field_layout.alignment()).ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

            layouts.push(CodegenFieldLayout::new(*reference, *field, offset));

            offset = offset
                .checked_add(field_layout.size())
                .ok_or(CodegenPreparationError::LayoutOverflow(ty))?;
        }

        self.codegen_type(element, realization)?;

        let element_layout = sized_layout(realization.mappings, element)?;

        alignment = alignment.max(element_layout.alignment());

        if let Some(requested) = requested_alignment.and_then(NonZeroU64::new) {
            alignment = alignment.max(requested);
        }

        ensure_target_alignment(ty, alignment, realization.target)?;

        let offset = align_to(offset, element_layout.alignment()).ok_or(CodegenPreparationError::LayoutOverflow(ty))?;

        Ok(CodegenTypeMapping::new(
            ty,
            TargetValueLayout::new(offset, alignment, contract),
            CodegenTypeKind::aggregate(layouts),
        )
        .with_behavior(Some(bray_codegen::CodegenTypeBehavior::FlexibleAggregate { element, offset })))
    }

    pub(in crate::compilation) fn resolve_codegen_type(
        &self,
        template: &bray_symbols::TypeExpressionTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        let Some(ty) = self.resolve_declared_type(template, cancellation)? else {
            return Err(ProductQueryFailure::missing(
                ProductQueryContext::Substitution(substitution),
                ProductDataKind::ResolvedType,
            )
            .into());
        };

        let ty = self
            .semantic_value_store()?
            .substitute_type(ty, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        // The generic arguments can decide the members of traits and the constant expressions that the type names.
        self.with_selected_type_members(ty, cancellation)
    }

    /// Returns a declared type with its type parameters left open. A type with an invalid constant has none.
    pub(in crate::compilation) fn resolve_declared_type(
        &self,
        template: &bray_symbols::TypeExpressionTemplate,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let constants = self.checked_constant_terms_for_templates_with_cancellation([template], cancellation)?;

        Ok(bray_checker::resolve_type_expression_template(
            self.semantic_value_store()?,
            template,
            constants.value(),
        ))
    }

    pub(super) fn plain_storage_atomic_representation(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<TargetAtomicRepresentation>, FactQueryError> {
        let target = match self.selected_target().codegen_target() {
            Ok(target) => target,
            // A target without native code generation has no atomic storage.
            Err(bray_codegen::CodegenTargetBuildError::UnsupportedProfile) => return Ok(None),
            Err(error) => return Err(error.into()),
        };

        let mut mappings = BTreeMap::new();

        match self.codegen_type(ty, &mut CodegenTypeRealization::new(&target, cancellation, &mut mappings)) {
            Ok(()) => {}
            Err(CodegenPreparationError::UnsupportedType(_) | CodegenPreparationError::LayoutOverflow(_)) => {
                return Ok(None);
            }
            Err(error) => return Err(realization_query_error(error)),
        }

        let size = mappings
            .get(&ty)
            .and_then(CodegenTypeMapping::layout)
            .filter(|_| atomic_storage_is_padding_free(ty, &mappings))
            .map(TargetValueLayout::size);

        Ok(size.and_then(TargetAtomicRepresentation::for_storage_size))
    }

    pub(in crate::compilation) fn atomic_representation_for_type(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<TargetAtomicRepresentation>, FactQueryError> {
        let target = self.selected_target().profile();

        match atomic_representation_for_type(self, ty, target, cancellation) {
            Ok(Some(representation)) if target.properties().atomics().representation(representation).is_available() => {
                Ok(Some(representation))
            }
            Ok(_) => Ok(None),
            Err(CodegenPreparationError::UnsupportedType(_) | CodegenPreparationError::LayoutOverflow(_)) => Ok(None),
            Err(error) => Err(realization_query_error(error)),
        }
    }

    pub(super) fn codegen_signature_types(
        &self,
        signature: &CodegenCallableSignature,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<(), CodegenPreparationError> {
        for ty in signature_types(signature) {
            self.codegen_type(ty, realization)?;
        }

        Ok(())
    }
}
/// Returns the query failure of a type realization that failed for another reason than an unrepresentable type.
fn realization_query_error(error: CodegenPreparationError) -> FactQueryError {
    match error {
        CodegenPreparationError::Query(error) => error,
        // Type realization reads only the type graph, declared representations, and layouts. Every other failure it
        // can meet arrives as a query failure.
        error => panic!("type realization failed outside its type, layout, and query contract: {error:?}"),
    }
}

/// Returns a mapping of a data address and a length, or of a string, with the lengths that nothing in memory can have.
///
/// The address of an empty slice can be null.
fn with_unused_lengths(mapping: CodegenTypeMapping, target: &CodegenTarget) -> CodegenTypeMapping {
    let CodegenTypeKind::Aggregate(fields) = mapping.kind() else {
        panic!("a slice consists of its address and its length: {mapping:?}");
    };

    let length = fields.last().expect("a slice has a length");
    let width = target.machine().pointer_width_bits();

    let lengths = CodegenUnusedPatterns::above(target.profile().machine().size_limit(), width)
        .map(|lengths| lengths.inside(length.offset_bytes()));

    mapping.with_unused_patterns(lengths)
}

/// Returns the values of a union's tag that name no variant.
fn unused_tags(tag: &CodegenTypeMapping, variants: &[CodegenUnionVariantLayout]) -> Option<CodegenUnusedPatterns> {
    let (CodegenTypeKind::UnsignedInteger(width) | CodegenTypeKind::SignedInteger(width)) = tag.kind() else {
        return None;
    };

    // The bits of a negative tag are above those of every other value.
    let last = variants
        .iter()
        .map(|variant| variant.tag().and_then(IntegerConstant::to_u64))
        .try_fold(0, |last, tag| Some(last.max(tag?)))?;

    CodegenUnusedPatterns::above(last, *width)
}
