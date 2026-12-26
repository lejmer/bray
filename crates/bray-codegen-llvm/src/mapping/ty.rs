use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use bray_codegen::{
    CodegenAbiScalar, CodegenAggregateCoercion, CodegenBitPattern, CodegenCallableSignature, CodegenFailure,
    CodegenInstanceKey, CodegenMappings, CodegenParameterMapping, CodegenPatternScalar, CodegenResultMapping,
    CodegenTarget, CodegenTypeBehavior, CodegenTypeKind, CodegenTypeMapping, TargetScalarKind,
};
use bray_symbols::TypeId;
use inkwell::AddressSpace;
use inkwell::context::Context;
use inkwell::targets::TargetData;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType};

#[derive(Clone, Copy)]
struct Representation<'context> {
    storage: BasicTypeEnum<'context>,
    address: bool,
}

/// Task-local LLVM type realization of immutable code generation mappings.
pub(crate) struct LlvmTypeMappings<'context, 'mappings> {
    context: &'context Context,
    mappings: &'mappings CodegenMappings,
    target: &'mappings CodegenTarget,
    target_data: &'mappings TargetData,
    instance: Option<&'mappings CodegenInstanceKey>,
    mapped: BTreeMap<TypeId, Representation<'context>>,
    active: BTreeSet<TypeId>,
}

impl<'context, 'mappings> LlvmTypeMappings<'context, 'mappings> {
    pub(crate) fn new(
        context: &'context Context,
        mappings: &'mappings CodegenMappings,
        target: &'mappings CodegenTarget,
        target_data: &'mappings TargetData,
    ) -> Self {
        Self {
            context,
            mappings,
            target,
            target_data,
            instance: None,
            mapped: BTreeMap::new(),
            active: BTreeSet::new(),
        }
    }

    pub(crate) const fn context(&self) -> &'context Context {
        self.context
    }

    pub(crate) const fn mappings(&self) -> &'mappings CodegenMappings {
        self.mappings
    }

    pub(crate) const fn target_data(&self) -> &'mappings TargetData {
        self.target_data
    }

    pub(crate) const fn target(&self) -> &'mappings CodegenTarget {
        self.target
    }

    pub(crate) const fn select_instance(&mut self, instance: &'mappings CodegenInstanceKey) {
        self.instance = Some(instance);
    }

    pub(crate) fn default_pointer_type(&self) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        self.map_pointer(bray_codegen::TargetAddressSpaceKind::Default)
    }

    #[cfg(test)]
    pub(crate) fn map_all(&mut self) -> Result<(), CodegenFailure> {
        for mapping in self.mappings.types() {
            self.map(mapping.ty())?;
        }

        Ok(())
    }

    pub(crate) fn map(&mut self, ty: TypeId) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        self.representation(ty).map(|mapped| mapped.storage)
    }

    pub(crate) fn value_type(&mut self, ty: TypeId) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let mapped = self.representation(ty)?;

        if mapped.address {
            self.default_pointer_type()
        } else {
            Ok(mapped.storage)
        }
    }

    pub(crate) fn is_address_value(&mut self, ty: TypeId) -> Result<bool, CodegenFailure> {
        self.representation(ty).map(|mapped| mapped.address)
    }

    fn representation(&mut self, ty: TypeId) -> Result<Representation<'context>, CodegenFailure> {
        if let Some(instance) = self.instance {
            let Some(mapping) = self.mappings.instance_ty(instance, ty) else {
                panic!("codegen instance {instance:?} has no mapping for type {ty:?}");
            };

            if mapping.ty() != ty {
                return self.representation(mapping.ty());
            }
        }

        if self.active.contains(&ty) {
            panic!("LLVM type realization recursed while mapping type {ty:?}");
        }

        if let Some(mapped) = self.mapped.get(&ty) {
            return Ok(*mapped);
        }

        let Some(mapping) = self.mappings.ty(ty) else {
            panic!("codegen mappings contain no realization for type {ty:?}");
        };

        if mapping.backend_type() != ty {
            let mut mapped = self.representation(mapping.backend_type())?;

            if matches!(
                mapping.behavior(),
                Some(
                    CodegenTypeBehavior::PanicReport
                        | CodegenTypeBehavior::String
                        | CodegenTypeBehavior::FlexibleAggregate { .. }
                )
            ) {
                mapped.address = false;
            }

            self.mapped.insert(ty, mapped);

            return Ok(mapped);
        }

        self.active.insert(ty);

        let mapped = self.map_kind(mapping)?;

        self.active.remove(&ty);

        if let Some(layout) = mapping.layout() {
            assert!(
                layout_matches(self.target_data, mapped, layout),
                "LLVM type layout disagrees with its established mapping: type={ty:?}, kind={:?}, expected={layout:?}, actual_store_size={}, actual_alignment={}",
                mapping.kind(),
                self.target_data.get_store_size(&mapped),
                self.target_data.get_abi_alignment(&mapped)
            );
        }

        // Preserve large aggregate values as storage instead of byte-array SSA values.
        // Protected descriptors keep their established value protocols.
        let ordinary = match mapping.behavior() {
            None => true,
            Some(
                CodegenTypeBehavior::PanicReport
                | CodegenTypeBehavior::String
                | CodegenTypeBehavior::FlexibleAggregate { .. },
            ) => false,
        };

        let address = match mapping.kind() {
            CodegenTypeKind::Nullable { element, .. } => self.is_address_value(*element)?,
            CodegenTypeKind::Aggregate(_) | CodegenTypeKind::Array { .. } | CodegenTypeKind::Union { .. } => {
                ordinary
                    && mapping.layout().is_some_and(|layout| {
                        layout.size() > u64::from(self.target_data.get_pointer_byte_size(None)) * 2
                    })
            }
            _ => false,
        };

        let mapped = Representation { storage: mapped, address };

        self.mapped.insert(ty, mapped);

        Ok(mapped)
    }

    pub(crate) fn function_type(
        &mut self,
        signature: &CodegenCallableSignature,
    ) -> Result<FunctionType<'context>, CodegenFailure> {
        let mut parameters = Vec::new();

        if let CodegenResultMapping::Indirect { pointer, .. } = signature.result() {
            parameters.push(self.map(*pointer)?.into());
        }

        for parameter in signature.parameters() {
            if let CodegenParameterMapping::Direct { coercion: Some(coercion), .. } = parameter {
                for piece in coercion.pieces() {
                    parameters.push(self.abi_scalar_type(piece.scalar)?.into());
                }

                continue;
            }

            let ty = match parameter {
                CodegenParameterMapping::Ignore => continue,
                CodegenParameterMapping::Direct { ty, .. } => *ty,
                CodegenParameterMapping::Indirect { pointer, .. } => *pointer,
            };

            parameters.push(BasicMetadataTypeEnum::from(self.map(ty)?));
        }

        if signature.has_panic_report_context() {
            parameters.push(self.default_pointer_type()?.into());
        }

        match signature.result() {
            CodegenResultMapping::Void | CodegenResultMapping::Indirect { .. } => {
                Ok(self.context.void_type().fn_type(&parameters, signature.is_variadic()))
            }
            CodegenResultMapping::Direct { ty, coercion, .. } => {
                let result = match coercion {
                    Some(coercion) => self.coercion_result_type(coercion)?,
                    None => self.map(*ty)?,
                };

                Ok(result.fn_type(&parameters, signature.is_variadic()))
            }
        }
    }

    pub(crate) fn abi_scalar_type(&self, scalar: CodegenAbiScalar) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        Ok(match scalar {
            CodegenAbiScalar::Integer(width) => self
                .context
                .custom_width_int_type(NonZeroU32::new(u32::from(width.get())).expect("ABI integer width is nonzero"))
                .unwrap_or_else(|report| panic!("ABI integer width {width} must be representable in LLVM: {report}"))
                .into(),
            CodegenAbiScalar::Float32 => self.context.f32_type().into(),
            CodegenAbiScalar::Float64 => self.context.f64_type().into(),
            CodegenAbiScalar::Float32Pair => self.context.f32_type().vec_type(2).into(),
            CodegenAbiScalar::IntegerVector128 => self.context.i64_type().vec_type(2).into(),
            // LLVM keeps the elements of an array parameter together. It could split separate parameters or a structure
            // between registers and the stack.
            CodegenAbiScalar::ConsecutiveIntegers => self.context.i64_type().array_type(2).into(),
            CodegenAbiScalar::ConsecutiveFloats { bits, count } => self
                .map_scalar(TargetScalarKind::Float(bits))?
                .array_type(u32::from(count.get()))
                .into(),
        })
    }

    pub(crate) fn coercion_result_type(
        &self,
        coercion: &CodegenAggregateCoercion,
    ) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let pieces = coercion
            .pieces()
            .iter()
            .map(|piece| self.abi_scalar_type(piece.scalar))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(if pieces.len() == 1 {
            pieces[0]
        } else {
            self.context.struct_type(&pieces, false).into()
        })
    }

    fn map_kind(&mut self, mapping: &CodegenTypeMapping) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        if mapping.behavior() == Some(bray_codegen::CodegenTypeBehavior::PanicReport) {
            return Ok(crate::native::panic_report_type(self.context).into());
        }

        match mapping.kind() {
            CodegenTypeKind::Unit => Ok(self.context.struct_type(&[], false).into()),
            CodegenTypeKind::Boolean => self.map_scalar(TargetScalarKind::Boolean),
            CodegenTypeKind::SignedInteger(width) | CodegenTypeKind::UnsignedInteger(width) => {
                self.map_scalar(TargetScalarKind::Integer(*width))
            }
            CodegenTypeKind::Float(width) => self.map_scalar(TargetScalarKind::Float(*width)),
            CodegenTypeKind::Pointer { address_space, .. } => self.map_pointer(*address_space),
            CodegenTypeKind::Callable(_) => self.map_pointer(bray_codegen::TargetAddressSpaceKind::Function),
            CodegenTypeKind::Opaque => Ok(self.context.struct_type(&[], false).into()),
            CodegenTypeKind::Aggregate(fields) => self.map_aggregate(mapping, fields),
            // The LLVM type of a Boolean cannot hold the bit pattern of an absent value, but whole bytes can.
            CodegenTypeKind::Nullable { absent, .. } if absent.scalar() == CodegenPatternScalar::Boolean => {
                self.map_words(mapping)
            }
            CodegenTypeKind::Nullable { element, .. } => self.map(*element),
            CodegenTypeKind::Array { element, length } => {
                let length = crate::conversion::target_value(
                    *length,
                    bray_diagnostics::DiagnosticTargetConstraint::ArrayLength,
                )?;

                Ok(self.map(*element)?.array_type(length).into())
            }
            CodegenTypeKind::UnsizedSlice { .. } => self.map_unsized_slice(),
            CodegenTypeKind::UnsizedTraitView => self.map_unsized_trait_view(),
            CodegenTypeKind::Union { .. } => self.map_words(mapping),
        }
    }

    fn map_unsized_slice(&self) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let pointer = self.map_pointer(bray_codegen::TargetAddressSpaceKind::Default)?;

        let length = self.context.ptr_sized_int_type(self.target_data, None).into();

        Ok(self.context.struct_type(&[pointer, length], false).into())
    }

    fn map_unsized_trait_view(&self) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let pointer = self.map_pointer(bray_codegen::TargetAddressSpaceKind::Default)?;

        Ok(self.context.struct_type(&[pointer, pointer], false).into())
    }

    fn map_scalar(&self, kind: TargetScalarKind) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        match kind {
            TargetScalarKind::Boolean => Ok(self.context.bool_type().into()),
            TargetScalarKind::Integer(width) => {
                let width = NonZeroU32::new(u32::from(width.get())).unwrap_or(NonZeroU32::MIN);

                let integer = self.context.custom_width_int_type(width).unwrap_or_else(|report| {
                    panic!("native target integer width {width} must be representable in LLVM: {report}")
                });

                Ok(integer.into())
            }
            TargetScalarKind::Float(width) => match width.get() {
                16 => Ok(self.context.f16_type().into()),
                32 => Ok(self.context.f32_type().into()),
                64 => Ok(self.context.f64_type().into()),
                128 => Ok(self.context.f128_type().into()),
                width => panic!("native target scalar layouts define no {width}-bit float"),
            },
        }
    }

    fn map_pointer(
        &self,
        kind: bray_codegen::TargetAddressSpaceKind,
    ) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let number = self.target.data_layout().address_space(kind).unwrap_or_else(|| {
            panic!(
                "native target {:?} must map the {kind:?} address space that a mapped type requires",
                self.target.triple()
            )
        });

        let address_space = crate::conversion::address_space(number)?;

        Ok(self.context.ptr_type(address_space).into())
    }

    fn map_aggregate(
        &mut self,
        mapping: &CodegenTypeMapping,
        fields: &[bray_codegen::CodegenFieldLayout],
    ) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let layout = mapping
            .layout()
            .expect("LLVM type realization requires an established mapping or value");

        let mut current_offset = 0_u64;
        let mut elements = Vec::new();
        let mut field_elements = Vec::new();

        for field in fields {
            if field.offset_bytes() < current_offset {
                panic!("LLVM type realization violated an established compiler contract");
            }

            let Some(field_mapping) = self.mappings.ty(field.ty()) else {
                panic!("LLVM type realization violated an established compiler contract");
            };

            let field_layout = field_mapping
                .layout()
                .expect("LLVM type realization requires an established mapping or value");

            push_padding(
                self.context,
                &mut elements,
                explicit_padding(current_offset, field, field_layout),
            )?;

            let field_type = self.map(field.ty())?;

            // A packed wrapper removes the alignment that LLVM would otherwise require at this position.
            let field_type = if field.is_packed() {
                self.context.struct_type(&[field_type], true).into()
            } else {
                field_type
            };

            let element = crate::conversion::target_value(
                elements.len(),
                bray_diagnostics::DiagnosticTargetConstraint::AggregateFieldCount,
            )?;

            elements.push(field_type);
            field_elements.push((element, field.offset_bytes()));

            current_offset = field
                .offset_bytes()
                .checked_add(field_layout.size())
                .expect("LLVM type realization requires an established mapping or value");
        }

        if current_offset > layout.size() {
            panic!("LLVM type realization violated an established compiler contract");
        }

        // LLVM rounds the size of a structure up to its alignment.
        if current_offset.next_multiple_of(layout.alignment().get()) != layout.size() {
            push_padding(self.context, &mut elements, layout.size() - current_offset)?;
        }

        push_alignment_carrier(self.context, &mut elements, mapping)?;

        // Without a name, equal structures are one type in every module. Link-time optimization cannot inline a call
        // when it does not recognize the type that its module declares for the function.
        let structure = self.context.struct_type(&elements, false);

        assert!(
            field_elements.iter().all(|(element, expected)| {
                self.target_data.offset_of_element(&structure, *element) == Some(*expected)
            }),
            "LLVM aggregate field offsets disagree with their established mapping: type={:?}, expected={field_elements:?}, actual={:?}",
            mapping.ty(),
            field_elements
                .iter()
                .map(|(element, _)| self.target_data.offset_of_element(&structure, *element))
                .collect::<Vec<_>>()
        );

        Ok(structure.into())
    }

    /// Maps a type whose parts have no common LLVM type.
    fn map_words(&mut self, mapping: &CodegenTypeMapping) -> Result<BasicTypeEnum<'context>, CodegenFailure> {
        let layout = mapping
            .layout()
            .expect("LLVM type realization requires an established mapping or value");

        // Words as wide as the alignment allows let a small value travel in registers.
        let word = layout
            .alignment()
            .get()
            .min(u64::from(self.target_data.get_pointer_byte_size(None)));

        let word_bits = NonZeroU32::new(u32::try_from(word * 8).expect("a pointer-sized word has few bits"))
            .expect("alignment is nonzero");

        let word_type = self
            .context
            .custom_width_int_type(word_bits)
            .unwrap_or_else(|report| panic!("a {word}-byte word must be representable in LLVM: {report}"));

        let words = crate::conversion::target_value(
            layout.size() / word,
            bray_diagnostics::DiagnosticTargetConstraint::PaddingSize,
        )?;

        let mut elements = vec![word_type.array_type(words).into()];

        push_alignment_carrier(self.context, &mut elements, mapping)?;

        let structure = self.context.struct_type(&elements, false);

        Ok(structure.into())
    }
}

/// Returns the type that reads the scalar of a bit pattern.
pub(crate) fn pattern_scalar_type(context: &Context, pattern: CodegenBitPattern) -> BasicTypeEnum<'_> {
    match pattern.scalar() {
        CodegenPatternScalar::Pointer => context.ptr_type(AddressSpace::default()).into(),
        // A Boolean's byte has more values than the LLVM type of a Boolean.
        CodegenPatternScalar::Boolean => context.i8_type().into(),
        CodegenPatternScalar::Integer(width) => context
            .custom_width_int_type(width.into())
            .unwrap_or_else(|report| panic!("integer width {width} must be representable in LLVM: {report}"))
            .into(),
    }
}

/// Returns how many bytes of padding an aggregate has to spell out in front of a field when what comes before it ends at
/// `end`.
///
/// LLVM aligns the fields of a structure by itself. It never copies the padding that this adds, while it copies spelled
/// out padding byte by byte.
pub(crate) fn explicit_padding(
    end: u64,
    field: &bray_codegen::CodegenFieldLayout,
    layout: bray_target::TargetValueLayout,
) -> u64 {
    let alignment = if field.is_packed() {
        1
    } else {
        layout.alignment().get()
    };

    if end.next_multiple_of(alignment) == field.offset_bytes() {
        0
    } else {
        field.offset_bytes() - end
    }
}

fn push_padding<'context>(
    context: &'context Context,
    elements: &mut Vec<BasicTypeEnum<'context>>,
    size: u64,
) -> Result<(), CodegenFailure> {
    if size == 0 {
        return Ok(());
    }

    let size = crate::conversion::target_value(size, bray_diagnostics::DiagnosticTargetConstraint::PaddingSize)?;

    elements.push(context.i8_type().array_type(size).into());

    Ok(())
}

fn push_alignment_carrier<'context>(
    context: &'context Context,
    elements: &mut Vec<BasicTypeEnum<'context>>,
    mapping: &CodegenTypeMapping,
) -> Result<(), CodegenFailure> {
    let alignment = mapping
        .layout()
        .expect("LLVM type realization requires an established mapping or value")
        .alignment()
        .get();

    let lanes = crate::conversion::target_value(
        alignment,
        bray_diagnostics::DiagnosticTargetConstraint::AlignmentCarrierLanes,
    )?;

    // Wide integers have target-limited ABI alignment. A zero-length vector array supplies
    // the requested power-of-two alignment without adding payload bytes or instructions.
    let carrier = context.i8_type().vec_type(lanes);

    elements.push(carrier.array_type(0).into());

    Ok(())
}

fn layout_matches(target_data: &TargetData, ty: BasicTypeEnum<'_>, layout: bray_target::TargetValueLayout) -> bool {
    target_data.get_store_size(&ty) == layout.size()
        && u64::from(target_data.get_abi_alignment(&ty)) == layout.alignment().get()
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU64};

    use bray_codegen::test_support::codegen_request;
    use bray_codegen::{
        CodegenFieldLayout, CodegenMappings, CodegenResultMapping, CodegenTypeKind, CodegenTypeMapping,
        TargetAddressSpaceKind,
    };
    use bray_symbols::testing::intern_type;
    use bray_symbols::{SemanticValueStore, TypeData};
    use bray_target::{TargetLayoutContract, TargetValueLayout};
    use inkwell::context::Context;

    use super::LlvmTypeMappings;
    use crate::machine::LlvmTargetMachine;

    #[test]
    fn demanded_types_map_to_exact_llvm_representations() {
        let fixture = codegen_request();
        let request = fixture.request();
        let types = mapped_type_fixture();
        let mappings = combined_mappings(request, &types);

        let Ok(machine) = LlvmTargetMachine::create(request.target()) else {
            panic!("test target must construct an LLVM machine");
        };

        let target_data = machine.target_data();
        let context = Context::create();

        let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

        assert_eq!(llvm.map_all(), Ok(()));

        let representations: Vec<_> = types
            .mappings
            .iter()
            .map(|mapping| llvm.map(mapping.ty()).map(|ty| ty.print_to_string().to_string()))
            .collect();

        assert!(representations.iter().all(Result::is_ok));

        assert_eq!(
            llvm.map(types.unsized_slice).map(|ty| ty.print_to_string().to_string()),
            Ok("{ ptr, i64 }".to_owned())
        );

        assert_eq!(
            llvm.map(types.unsized_trait_view).map(|ty| ty.print_to_string().to_string()),
            Ok("{ ptr, ptr }".to_owned())
        );
    }

    #[test]
    fn equal_structures_are_the_same_type_whatever_a_module_maps_first() {
        let fixture = codegen_request();
        let request = fixture.request();
        let types = mapped_type_fixture();
        let mappings = combined_mappings(request, &types);

        let Ok(machine) = LlvmTargetMachine::create(request.target()) else {
            panic!("test target must construct an LLVM machine");
        };

        let target_data = machine.target_data();
        let context = Context::create();

        let mapped = |order: [bray_symbols::TypeId; 2]| {
            let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

            order.map(|ty| llvm.map(ty).unwrap_or_else(|error| panic!("fixture type must map: {error:?}")))
        };

        let [aggregate, union] = mapped([types.aggregate, types.union]);

        assert_eq!(mapped([types.union, types.aggregate]), [union, aggregate]);
    }

    #[test]
    #[should_panic(expected = "LLVM aggregate field offsets disagree with their established mapping")]
    fn aggregate_mapping_exposes_inconsistent_established_field_offsets() {
        let fixture = codegen_request();
        let request = fixture.request();
        let mappings = request.mappings();
        let types = mapped_type_fixture();
        let invalid_aggregate = types.invalid_aggregate;
        let four = NonZeroU64::new(4).unwrap_or(NonZeroU64::MIN);

        let invalid = CodegenTypeMapping::new(
            invalid_aggregate,
            layout(8, four),
            CodegenTypeKind::aggregate([
                CodegenFieldLayout::new(None, types.byte, 0),
                CodegenFieldLayout::new(None, types.scalar, 1),
            ]),
        );

        let all_types = mappings.types().iter().cloned().chain(types.mappings).chain([invalid]);

        let mappings = CodegenMappings::new(
            request.unit(),
            request.target(),
            all_types,
            mappings.instance_types().iter().cloned(),
            mappings.symbols().iter().cloned(),
            mappings.constants().iter().cloned(),
            mappings.constant_terms().iter().cloned(),
            mappings.callables().iter().cloned(),
            mappings.operations().iter().cloned(),
            mappings.static_storages().iter().cloned(),
            mappings.native_storages().iter().cloned(),
            mappings.terminators().iter().cloned(),
            mappings.debug_locations().iter().cloned(),
        );

        let Ok(machine) = LlvmTargetMachine::create(request.target()) else {
            panic!("test target must construct an LLVM machine");
        };

        let target_data = machine.target_data();
        let context = Context::create();
        let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

        let _ = llvm.map(invalid_aggregate);
    }

    #[test]
    fn alignment_carriers_preserve_small_and_overaligned_aggregate_layouts() {
        let fixture = codegen_request();
        let request = fixture.request();

        let machine =
            LlvmTargetMachine::create(request.target()).expect("fixture `LlvmTargetMachine::create` call must succeed");

        let target_data = machine.target_data();
        let context = Context::create();

        for alignment in [1, 2, 4, 8, 16, 32, 64, 128] {
            let mut types = mapped_type_fixture();
            let alignment = NonZeroU64::new(alignment).expect("fixture non zero u64 must be valid");

            let mapping = types
                .mappings
                .iter_mut()
                .find(|mapping| mapping.ty() == types.aggregate)
                .expect("fixture lookup must find its expected value");

            *mapping = CodegenTypeMapping::new(
                types.aggregate,
                layout(alignment.get(), alignment),
                CodegenTypeKind::aggregate([CodegenFieldLayout::new(None, types.byte, 0)]),
            );

            let mappings = combined_mappings(request, &types);

            let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

            let mapped = llvm
                .map(types.aggregate)
                .unwrap_or_else(|error| panic!("alignment {alignment}: {error:?}"));

            assert_eq!(target_data.get_store_size(&mapped), alignment.get());

            assert_eq!(u64::from(target_data.get_abi_alignment(&mapped)), alignment.get());
        }
    }

    #[test]
    fn aggregates_spell_out_only_the_padding_that_llvm_does_not_add() {
        let fixture = codegen_request();
        let request = fixture.request();

        let machine = LlvmTargetMachine::create(request.target())
            .unwrap_or_else(|error| panic!("test target must construct an LLVM machine: {error:?}"));

        let target_data = machine.target_data();
        let context = Context::create();
        let four = NonZeroU64::new(4).expect("the alignment is not zero");

        // The offsets of a byte and a four-byte field, the size that they give, and the elements in front of the
        // alignment carrier.
        for (byte, scalar, size, expected) in [
            (0, 4, 8, "{ i8, i32,"),
            (4, 0, 8, "{ i32, i8,"),
            (0, 8, 12, "{ i8, [7 x i8], i32,"),
            (4, 0, 12, "{ i32, i8, [7 x i8],"),
        ] {
            let mut types = mapped_type_fixture();

            let mut fields = [
                CodegenFieldLayout::new(None, types.byte, byte),
                CodegenFieldLayout::new(None, types.scalar, scalar),
            ];

            fields.sort_by_key(CodegenFieldLayout::offset_bytes);

            types.mappings.push(CodegenTypeMapping::new(
                types.invalid_aggregate,
                layout(size, four),
                CodegenTypeKind::aggregate(fields),
            ));

            let mappings = combined_mappings(request, &types);
            let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

            let mapped = llvm
                .map(types.invalid_aggregate)
                .unwrap_or_else(|error| panic!("{expected}: {error:?}"));

            assert_eq!(target_data.get_store_size(&mapped), size);

            let text = mapped.print_to_string().to_string();

            assert!(text.contains(expected), "{expected}: {text}");
        }
    }

    #[test]
    fn small_unions_consist_of_words() {
        let fixture = codegen_request();
        let request = fixture.request();

        let machine = LlvmTargetMachine::create(request.target())
            .unwrap_or_else(|error| panic!("test target must construct an LLVM machine: {error:?}"));

        let target_data = machine.target_data();
        let context = Context::create();

        for (alignment, expected) in [
            (1, "{ [16 x i8],"),
            (4, "{ [4 x i32],"),
            (8, "{ [2 x i64],"),
            (16, "{ [2 x i64],"),
        ] {
            let mut types = mapped_type_fixture();
            let alignment = NonZeroU64::new(alignment).expect("the alignment is not zero");

            let mapping = types
                .mappings
                .iter_mut()
                .find(|mapping| mapping.ty() == types.union)
                .expect("the fixture maps its union");

            *mapping =
                CodegenTypeMapping::new(types.union, layout(16, alignment), CodegenTypeKind::union(types.scalar, []));

            let mappings = combined_mappings(request, &types);
            let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

            let mapped = llvm
                .map(types.union)
                .unwrap_or_else(|error| panic!("alignment {alignment}: {error:?}"));

            assert_eq!(target_data.get_store_size(&mapped), 16);
            assert_eq!(u64::from(target_data.get_abi_alignment(&mapped)), alignment.get());

            let text = mapped.print_to_string().to_string();

            assert!(text.contains(expected), "{expected}: {text}");
        }
    }

    #[test]
    fn packed_fields_keep_their_offsets_and_the_layout_of_their_aggregate() {
        let fixture = codegen_request();
        let request = fixture.request();

        let machine = LlvmTargetMachine::create(request.target())
            .unwrap_or_else(|error| panic!("test target must construct an LLVM machine: {error:?}"));

        let target_data = machine.target_data();
        let context = Context::create();

        // The packing, the offset of a four-byte field after a byte, and the size that they give.
        for (packing, offset, size) in [(1, 1, 5), (2, 2, 6)] {
            let mut types = mapped_type_fixture();
            let alignment = NonZeroU64::new(packing).expect("the packing is not zero");

            types.mappings.push(CodegenTypeMapping::new(
                types.invalid_aggregate,
                layout(size, alignment),
                CodegenTypeKind::aggregate([
                    CodegenFieldLayout::new(None, types.byte, 0),
                    CodegenFieldLayout::new(None, types.scalar, offset).packed(),
                ]),
            ));

            let mappings = combined_mappings(request, &types);
            let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

            let mapped = llvm
                .map(types.invalid_aggregate)
                .unwrap_or_else(|error| panic!("packing {packing}: {error:?}"));

            assert_eq!(target_data.get_store_size(&mapped), size);
            assert_eq!(u64::from(target_data.get_abi_alignment(&mapped)), packing);
        }
    }

    struct MappedTypeFixture {
        mappings: Vec<CodegenTypeMapping>,
        byte: bray_symbols::TypeId,
        scalar: bray_symbols::TypeId,
        aggregate: bray_symbols::TypeId,
        union: bray_symbols::TypeId,
        invalid_aggregate: bray_symbols::TypeId,
        unsized_slice: bray_symbols::TypeId,
        unsized_trait_view: bray_symbols::TypeId,
    }

    fn mapped_type_fixture() -> MappedTypeFixture {
        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("test semantic value store must be available");
        };

        let byte = intern_type(&store, TypeData::Error);
        let scalar = intern_type(&store, TypeData::tuple([byte]));
        let pointer = intern_type(&store, TypeData::Slice(scalar));
        let array = intern_type(&store, TypeData::tuple([scalar]));
        let aggregate = intern_type(&store, TypeData::tuple([scalar, scalar]));
        let callable = intern_type(&store, TypeData::Generator(scalar));
        let union = intern_type(&store, TypeData::Nullable(scalar));
        let invalid_aggregate = intern_type(&store, TypeData::tuple([byte, scalar]));
        let unsized_slice = intern_type(&store, TypeData::Slice(byte));
        let unsized_trait_view = intern_type(&store, TypeData::tuple([byte, byte, byte]));

        let one = NonZeroU64::MIN;
        let four = NonZeroU64::new(4).unwrap_or(NonZeroU64::MIN);
        let eight = NonZeroU64::new(8).unwrap_or(NonZeroU64::MIN);
        let byte_width = NonZeroU16::new(8).unwrap_or(NonZeroU16::MIN);
        let integer_width = NonZeroU16::new(32).unwrap_or(NonZeroU16::MIN);

        let mappings = vec![
            CodegenTypeMapping::new(byte, layout(1, one), CodegenTypeKind::UnsignedInteger(byte_width)),
            CodegenTypeMapping::new(scalar, layout(4, four), CodegenTypeKind::SignedInteger(integer_width)),
            CodegenTypeMapping::new(
                pointer,
                layout(8, eight),
                CodegenTypeKind::Pointer {
                    target: scalar,
                    address_space: TargetAddressSpaceKind::Default,
                },
            ),
            CodegenTypeMapping::new(array, layout(8, four), CodegenTypeKind::Array { element: scalar, length: 2 }),
            CodegenTypeMapping::new(
                aggregate,
                layout(8, four),
                CodegenTypeKind::aggregate([
                    CodegenFieldLayout::new(None, scalar, 0),
                    CodegenFieldLayout::new(None, scalar, 4),
                ]),
            ),
            CodegenTypeMapping::new(
                callable,
                layout(8, eight),
                CodegenTypeKind::callable(
                    [],
                    CodegenResultMapping::direct(scalar, None, []),
                    bray_symbols::CallableAbi::Bray,
                    false,
                ),
            ),
            CodegenTypeMapping::new(union, layout(8, eight), CodegenTypeKind::union(scalar, [])),
            CodegenTypeMapping::new_unsized(unsized_slice, CodegenTypeKind::UnsizedSlice { element: byte }),
            CodegenTypeMapping::new_unsized(unsized_trait_view, CodegenTypeKind::UnsizedTraitView),
            CodegenTypeMapping::new(intern_type(&store, TypeData::tuple([])), layout(0, one), CodegenTypeKind::Unit),
        ];

        MappedTypeFixture {
            mappings,
            byte,
            scalar,
            aggregate,
            union,
            invalid_aggregate,
            unsized_slice,
            unsized_trait_view,
        }
    }

    #[test]
    fn exact_integer_storage_layout_matches_llvm_targets() {
        for native in bray_target::NativeTarget::ALL {
            let fixture = bray_codegen::test_support::codegen_request_for_target_and_backend(
                native,
                codegen_request().request().backend().clone(),
            );

            let request = fixture.request();
            let mut types = mapped_type_fixture();

            let store = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

            let mut exact = Vec::new();

            for (width, bytes, scalar) in [
                (7, 1, bray_target::TargetScalarKind::I8),
                (17, 3, bray_target::TargetScalarKind::I32),
                (65, 9, bray_target::TargetScalarKind::I128),
                (129, 17, bray_target::TargetScalarKind::I128),
                (257, 33, bray_target::TargetScalarKind::I128),
            ] {
                for signed in [false, true] {
                    let bits = NonZeroU16::new(width).expect("fixture non zero u16 must be valid");
                    let ty = intern_type(&store, TypeData::ExactInteger { bits, signed });
                    let alignment = native.profile().properties().scalars().alignment(scalar);

                    let kind = if signed {
                        CodegenTypeKind::SignedInteger(bits)
                    } else {
                        CodegenTypeKind::UnsignedInteger(bits)
                    };

                    types.mappings.push(CodegenTypeMapping::new(ty, layout(bytes, alignment), kind));

                    exact.push((ty, width, bytes));
                }
            }

            let mappings = combined_mappings(request, &types);

            let machine = LlvmTargetMachine::create(request.target())
                .expect("fixture `LlvmTargetMachine::create` call must succeed");

            let target_data = machine.target_data();
            let context = Context::create();

            let mut llvm = LlvmTypeMappings::new(&context, &mappings, request.target(), &target_data);

            for (ty, width, bytes) in exact {
                let mapped = llvm.map(ty).expect("fixture `map` call must succeed");

                assert_eq!(mapped.into_int_type().get_bit_width(), u32::from(width), "{native:?}");

                assert_eq!(target_data.get_store_size(&mapped), bytes, "{native:?}");
            }
        }
    }

    fn combined_mappings(request: bray_codegen::CodegenRequest<'_>, types: &MappedTypeFixture) -> CodegenMappings {
        let mappings = request.mappings();

        let all_types = mappings.types().iter().cloned().chain(types.mappings.iter().cloned());

        CodegenMappings::new(
            request.unit(),
            request.target(),
            all_types,
            mappings.instance_types().iter().cloned(),
            mappings.symbols().iter().cloned(),
            mappings.constants().iter().cloned(),
            mappings.constant_terms().iter().cloned(),
            mappings.callables().iter().cloned(),
            mappings.operations().iter().cloned(),
            mappings.static_storages().iter().cloned(),
            mappings.native_storages().iter().cloned(),
            mappings.terminators().iter().cloned(),
            mappings.debug_locations().iter().cloned(),
        )
    }

    fn layout(size: u64, alignment: NonZeroU64) -> TargetValueLayout {
        TargetValueLayout::new(size, alignment, TargetLayoutContract::Default)
    }
}
