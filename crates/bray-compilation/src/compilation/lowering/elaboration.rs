use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_checker::body::{BodyFacts, BodyTerms, CleanupTypes, Obligations, cleanup_plan};
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirCleanupScalars, MirFieldReference, MirOperand, MirProjection, MirProjectionKind, MirUnit};
use bray_symbols::{
    BorrowKind, ConstantValueData, ConstantValueKind, DeclaredStorageShape, IntegerConstant, NamedTypeSymbolId,
    SemanticValueStoreError, StructSymbolId, SymbolOrdinal, TypeData, TypeId,
};

use super::super::Compilation;
use crate::fact::FactQueryError;

impl Compilation {
    /// Replaces the cleanup candidates of a lowered body with the cleanup that the body check decides.
    pub(super) fn elaborate_lowered_cleanup(&self, mir: MirUnit) -> Result<MirUnit, FactQueryError> {
        if mir.cleanup_candidates().is_empty() {
            return Ok(mir);
        }

        let constants = self.semantic_value_store()?;
        let facts = BodyFacts::new(&mir);
        let terms = BodyTerms::new(&mir, &facts, constants);
        let obligations = Obligations::new(&mir, &facts, &terms, constants, &|_| Arc::new([]));

        // A value that ends by its parts is one the body moves parts out of, so only those types need their parts.
        let paths = facts.move_paths();
        let mut moved_out = BTreeSet::new();

        for (storage, _) in mir.storages_with_ids() {
            paths.for_each_in(paths.root(storage), |path| {
                if !paths.children(path).is_empty() {
                    moved_out.insert(paths.ty(path));
                }
            });
        }

        let mut parts_of = HashMap::new();

        for ty in moved_out {
            parts_of.insert(ty, self.cleanup_parts(ty)?);
        }

        let parts = |ty: TypeId| -> Vec<MirProjection> {
            parts_of.get(&ty).cloned().unwrap_or_else(|| {
                panic!("the body check asks for the parts of {ty:?} only when the body moves parts out of it")
            })
        };

        let mut carriers = HashMap::new();

        for ty in mir
            .storages()
            .iter()
            .map(|storage| storage.ty())
            .chain(mir.values().iter().map(|value| value.ty()))
        {
            self.carries_borrows(ty, &mut BTreeSet::new(), &mut carriers)?;
        }

        let carries_borrows = |ty: TypeId| carriers[&ty];

        let scalar = |role: RepresentationRole| {
            let symbol = self
                .available_compiler_known_symbols()
                .representation_symbol::<StructSymbolId>(role)
                .unwrap_or_else(|| panic!("lowered bodies with cleanup have the compiler-known {role:?}"));

            constants.intern_non_generic_named_type(NamedTypeSymbolId::Struct(symbol))
        };

        let flag = scalar(RepresentationRole::ScalarBool).map_err(FactQueryError::SemanticValueStore)?;

        let flags = |array: TypeId, entry: TypeId| -> Result<TypeId, SemanticValueStoreError> {
            let TypeData::Array { length, .. } = constants.type_data(array) else {
                panic!("a body names the elements of a fixed array only, not of {array:?}");
            };

            constants.intern_type(TypeData::Array { element: entry, length: *length })
        };

        let borrow = |target: TypeId| constants.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target });

        let types = CleanupTypes {
            finalizer: &|_| None,
            parts: &parts,
            carries_borrows: &carries_borrows,
            flag,
            flags: &flags,
            borrow: &borrow,
        };

        let plan = cleanup_plan(&mir, &facts, &obligations, &types).map_err(FactQueryError::SemanticValueStore)?;

        let length = scalar(RepresentationRole::ScalarUsize).map_err(FactQueryError::SemanticValueStore)?;

        let integer = |value| {
            constants
                .intern_constant_value(ConstantValueData::new(
                    length,
                    ConstantValueKind::Integer(IntegerConstant::from_u64(value)),
                ))
                .map(|value| MirOperand::Constant { value, ty: length })
                .map_err(FactQueryError::SemanticValueStore)
        };

        let scalars = MirCleanupScalars { flag, zero: integer(0)?, one: integer(1)? };

        bray_lowering::elaborate_cleanup(&mir, &plan, &scalars).map_err(FactQueryError::MirCapacity)
    }

    /// Returns the parts that a partly moved value of `ty` ends one by one: the fields of a struct, the elements of a tuple,
    /// the contents of a nullable and the payload members of each union variant. A member without a name is reached by
    /// its position.
    fn cleanup_parts(&self, ty: TypeId) -> Result<Vec<MirProjection>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let part = |kind, result| MirProjection::new(kind, ty, result);
        let position = |index: usize| u32::try_from(index).expect("a value's parts are counted in `u32`");

        let parts = match values.type_data(ty) {
            TypeData::Tuple(elements) => elements
                .iter()
                .enumerate()
                .map(|(index, element)| part(MirProjectionKind::TupleField(position(index)), *element))
                .collect(),
            TypeData::Nullable(element) => vec![part(MirProjectionKind::NullableValue, *element)],
            TypeData::Named { definition, substitution } => {
                let cancellation = &self.state.cancellation;
                let representation = self.declared_type_representation_with_cancellation(*definition, cancellation)?;
                let mut parts = Vec::new();

                match representation.value().storage() {
                    DeclaredStorageShape::Structure(members) => {
                        for (index, member) in members.iter().enumerate() {
                            let kind = member.field().map_or_else(
                                || MirProjectionKind::TupleField(position(index)),
                                |field| MirProjectionKind::Field(MirFieldReference::Struct(field)),
                            );

                            parts
                                .push(part(kind, self.resolve_codegen_type(member.ty(), *substitution, cancellation)?));
                        }
                    }
                    DeclaredStorageShape::Union(variants) => {
                        for variant in variants.iter() {
                            for (index, member) in variant.members().iter().enumerate() {
                                let kind = match member.field() {
                                    Some(field) => {
                                        MirProjectionKind::ActiveUnionPayloadField { variant: variant.variant(), field }
                                    }
                                    None => MirProjectionKind::ActiveUnionPayloadElement {
                                        variant: variant.variant(),
                                        ordinal: SymbolOrdinal::new(position(index)),
                                    },
                                };

                                parts.push(part(
                                    kind,
                                    self.resolve_codegen_type(member.ty(), *substitution, cancellation)?,
                                ));
                            }
                        }
                    }
                }

                parts
            }
            _ => Vec::new(),
        };

        Ok(parts)
    }

    /// Whether a value of a type can contain a borrow, as the result dependencies of calls need it. Types whose structure
    /// isn't known here, such as type parameters, trait views and opaque foreign types, may.
    fn carries_borrows(
        &self,
        ty: TypeId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut HashMap<TypeId, bool>,
    ) -> Result<bool, FactQueryError> {
        if let Some(carries) = known.get(&ty) {
            return Ok(*carries);
        }

        let values = self.semantic_value_store()?;
        let available = self.available_compiler_known_symbols();

        let carries = match values.type_data(ty) {
            TypeData::Borrow { .. } => true,
            TypeData::ExactInteger { .. } | TypeData::Callable(_) => false,
            TypeData::Tuple(elements) => {
                let mut carries = false;

                for element in elements.iter() {
                    carries |= self.carries_borrows(*element, visiting, known)?;
                }

                carries
            }
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element) => self.carries_borrows(*element, visiting, known)?,
            TypeData::OwnedIndirection { target, .. } => self.carries_borrows(*target, visiting, known)?,
            TypeData::Named { definition, substitution } => match available.type_representation(values, ty) {
                Some(role) if role.numeric_kind().is_some() => false,
                Some(
                    RepresentationRole::Unit
                    | RepresentationRole::Never
                    | RepresentationRole::ScalarBool
                    | RepresentationRole::ScalarChar
                    | RepresentationRole::RawPointer
                    | RepresentationRole::FunctionPointer
                    | RepresentationRole::DevicePointer,
                ) => false,
                Some(role @ (RepresentationRole::Atomic | RepresentationRole::Uninit)) => {
                    let element = available
                        .unary_representation_argument(values, role, ty)
                        .expect("protected storage keeps its payload type");

                    self.carries_borrows(element, visiting, known)?
                }
                Some(RepresentationRole::Future | RepresentationRole::Task) => true,
                _ => self.fields_carry_borrows(*definition, *substitution, visiting, known)?,
            },
            TypeData::Error
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. }
            | TypeData::Generator(_)
            | TypeData::TraitView(_) => true,
        };

        known.insert(ty, carries);

        Ok(carries)
    }

    /// Whether some field of a named type can contain a borrow. A type reached again through its own fields adds nothing
    /// its other fields don't.
    fn fields_carry_borrows(
        &self,
        definition: NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut HashMap<TypeId, bool>,
    ) -> Result<bool, FactQueryError> {
        if !visiting.insert(definition) {
            return Ok(false);
        }

        let cancellation = &self.state.cancellation;

        if let Some(element) = self.raw_buffer_element(definition, substitution, cancellation)?
            && self.carries_borrows(element, visiting, known)?
        {
            visiting.remove(&definition);

            return Ok(true);
        }

        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;
        let declared = representation.value();

        if declared.is_recovered() || declared.is_incomplete() || declared.opaque_size().is_some() {
            visiting.remove(&definition);

            return Ok(true);
        }

        let templates: Vec<_> = match declared.storage() {
            DeclaredStorageShape::Structure(members) => members.iter().map(|member| member.ty()).collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members().iter().map(|member| member.ty()))
                .collect(),
        };

        let mut carries = false;

        for template in templates {
            let field = self.resolve_codegen_type(template, substitution, cancellation)?;

            if self.carries_borrows(field, visiting, known)? {
                carries = true;

                break;
            }
        }

        visiting.remove(&definition);

        Ok(carries)
    }
}
