use std::collections::BTreeMap;

use super::core::UnitTranslator;
use super::support::{llvm, next_helper};
use bray_codegen::{CodegenFailure, CodegenTypeKind};
use bray_ir::{
    ConstructionInputId, ConstructionTarget, ConversionTarget, MirAggregate, MirAggregateKind, MirConstruction,
    MirHelperReference, MirOperation, SelectedConversion,
};
use bray_symbols::TypeId;
use inkwell::values::{BasicValueEnum, PointerValue};

/// The longest repeated array prefix that gets one store per element.
///
/// Separate stores let LLVM keep the elements of a small array in registers.
const MAXIMUM_DIRECT_ELEMENTS: u64 = 16;

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn translate_aggregate(
        &mut self,
        operation: &MirOperation,
        aggregate: &MirAggregate,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let result = self.operation_result_type(operation);

        // The mapping is immutable, but operand translation mutates task-local caches.
        let kind = self
            .type_mapping(result)
            .map(|mapping| mapping.kind().clone())
            .expect("checked MIR construction translation requires an established mapping or value");

        if aggregate.kind() == MirAggregateKind::RepeatedArray
            && self.types.is_address_value(result)?
            && let CodegenTypeKind::Array { element: element_type, length } = &kind
        {
            let [element] = aggregate.operands() else {
                panic!("a checked repeated array has exactly one element operand");
            };

            let element = self.operand(element)?;

            return self.repeated_array(result, *element_type, *length, element).map(Into::into);
        }

        let mut value = self.unwritten_value(result, "aggregate.value")?;

        match aggregate.kind() {
            MirAggregateKind::Tuple | MirAggregateKind::Range => {
                let CodegenTypeKind::Aggregate(fields) = &kind else {
                    panic!("checked MIR construction translation violated an established compiler contract");
                };

                assert_eq!(aggregate.operands().len(), fields.len(), "an aggregate value has every field");

                for (index, operand) in aggregate.operands().iter().enumerate() {
                    let operand = self.operand(operand)?;

                    value = self.insert_aggregate_field(value, fields, index, operand)?;
                }
            }
            MirAggregateKind::Array => {
                let CodegenTypeKind::Array { length, .. } = kind else {
                    panic!("checked MIR construction translation violated an established compiler contract");
                };

                assert_eq!(aggregate.operands().len() as u64, length, "an array value has every element");

                for (index, operand) in aggregate.operands().iter().enumerate() {
                    let operand = self.operand(operand)?;

                    value = self.insert_array_element(value, result, index, operand)?;
                }
            }
            MirAggregateKind::RepeatedArray => {
                let [element] = aggregate.operands() else {
                    panic!("checked MIR construction translation violated an established compiler contract");
                };

                let CodegenTypeKind::Array { length, .. } = kind else {
                    panic!("checked MIR construction translation violated an established compiler contract");
                };

                let element = self.operand(element)?;

                let length = crate::conversion::resource_limit(
                    length,
                    bray_diagnostics::DiagnosticCodegenResource::ArrayLength,
                )?;

                for index in 0..length {
                    value = self.insert_array_element(value, result, index, element)?;
                }
            }
            MirAggregateKind::NullablePresent => {
                let [operand] = aggregate.operands() else {
                    panic!("checked MIR construction translation violated an established compiler contract");
                };

                let operand = self.operand(operand)?;

                value = self.construct_nullable_present(result, operand)?;
            }
        }

        Ok(value)
    }

    /// Builds an address-valued array whose elements all have the same value.
    ///
    /// The number of instructions must not depend on a large array length, because one store per element makes the
    /// optimization time of the unit grow much faster than the array.
    fn repeated_array(
        &mut self,
        ty: TypeId,
        element_type: TypeId,
        length: u64,
        element: BasicValueEnum<'context>,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let mapped = self.types.map(ty)?;
        let storage = self.allocate_temporary(mapped, "aggregate.repeated")?;

        if let BasicValueEnum::IntValue(element) = element {
            let byte = self.types.context().i8_type();

            let repeated = if element.is_null() {
                Some(byte.const_zero())
            } else {
                (element.get_type() == byte).then_some(element)
            };

            if let Some(repeated) = repeated {
                let count = self.pointer_integer_type().const_int(self.mapped_type_size(ty), false);

                llvm(self.builder.build_memset(storage, 1, repeated, count))?;

                return Ok(storage);
            }
        }

        let direct = length.min(MAXIMUM_DIRECT_ELEMENTS);
        let stride = self.mapped_type_size(element_type);

        for index in 0..direct {
            let destination = self.representation_offset_pointer(storage, array_offset(stride, index))?;

            self.store_value(destination, element, element_type)?;
        }

        // Every copy doubles the initialized prefix until it covers the array.
        let mut initialized = direct;

        while initialized < length {
            let copied = initialized.min(length - initialized);
            let destination = self.representation_offset_pointer(storage, array_offset(stride, initialized))?;
            let bytes = self.pointer_integer_type().const_int(array_offset(stride, copied), false);

            llvm(self.builder.build_memcpy(destination, 1, storage, 1, bytes))?;

            initialized += copied;
        }

        Ok(storage)
    }

    pub(super) fn translate_construction(
        &mut self,
        operation_id: bray_ir::MirOperationId,
        operation: &MirOperation,
        construction: &MirConstruction,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let helpers = self.operation_helpers(operation_id)?;
        let mut helpers = helpers.iter();
        let inputs = self.evaluate_construction_inputs(construction)?;

        let result = self.operation_result_type(operation);

        match construction.target() {
            ConstructionTarget::Struct(_) => {
                if helpers.next().is_some() {
                    panic!("checked MIR construction translation violated an established compiler contract");
                }

                self.construct_product(result, construction, &inputs)
            }
            ConstructionTarget::UnionVariant(variant) => {
                if helpers.next().is_some() {
                    panic!("checked MIR construction translation violated an established compiler contract");
                }

                self.construct_union(result, variant, construction, &inputs)
            }
            ConstructionTarget::TypeForm { callable, .. } => {
                let helper = next_helper(&mut helpers, &MirHelperReference::TypeForm(callable));
                let value = self.invoke_operation_helper(operation_id, helper, &inputs)?;
                let value = self.materialize_call_result(value, result)?;

                if helpers.next().is_some() {
                    panic!("checked MIR construction translation violated an established compiler contract");
                }

                Ok(value)
            }
        }
    }

    fn evaluate_construction_inputs(
        &mut self,
        construction: &MirConstruction,
    ) -> Result<Vec<BasicValueEnum<'context>>, CodegenFailure> {
        let mut values = BTreeMap::new();

        for input in construction.inputs() {
            let value = self.operand(input.value())?;

            if values.insert(input.ordinal(), value).is_some() {
                panic!("checked MIR construction translation violated an established compiler contract");
            }
        }

        (0..construction.inputs().len())
            .map(|ordinal| {
                let ordinal = crate::conversion::resource_limit(
                    ordinal,
                    bray_diagnostics::DiagnosticCodegenResource::ConstructionFieldOrdinal,
                )?;

                Ok(values
                    .get(&ordinal)
                    .copied()
                    .expect("construction inputs must cover every ordinal"))
            })
            .collect()
    }

    fn construct_product(
        &mut self,
        result: bray_symbols::TypeId,
        construction: &MirConstruction,
        inputs: &[BasicValueEnum<'context>],
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let mapping = self
            .type_mapping(result)
            .expect("checked MIR construction translation requires an established mapping or value");

        let CodegenTypeKind::Aggregate(fields) = mapping.kind() else {
            panic!("checked MIR construction translation violated an established compiler contract");
        };

        // Field layout is shared and must outlive the mapping borrow during operand translation.
        let fields = fields.clone();

        assert_eq!(
            construction.inputs().len(),
            fields.len(),
            "a constructed product has every field"
        );

        let mut value = self.unwritten_value(result, "construction.product")?;

        for construction_input in construction.inputs() {
            let input = construction_input.input();

            let input_value = inputs
                .get(crate::conversion::resource_limit::<usize, _>(
                    construction_input.ordinal(),
                    bray_diagnostics::DiagnosticCodegenResource::ConstructionInputOrdinal,
                )?)
                .expect("checked MIR construction translation requires an established mapping or value");

            let ConstructionInputId::StructField(field) = input else {
                panic!("checked MIR construction translation violated an established compiler contract");
            };

            let index = fields
                .iter()
                .position(|layout| layout.reference() == Some(bray_ir::MirFieldReference::Struct(field)))
                .expect("checked MIR construction translation requires an established mapping or value");

            value = self.insert_aggregate_field(value, &fields, index, *input_value)?;
        }

        Ok(value)
    }

    fn construct_union(
        &mut self,
        result: bray_symbols::TypeId,
        variant: bray_symbols::UnionVariantSymbolId,
        construction: &MirConstruction,
        inputs: &[BasicValueEnum<'context>],
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let mapping = self
            .type_mapping(result)
            .expect("checked MIR construction translation requires an established mapping or value");

        let variant = mapping
            .kind()
            .union_variant(variant)
            .cloned()
            .expect("checked MIR construction translation requires an established mapping or value");

        let llvm_type = self.types.map(result)?;
        let storage = self.allocate_temporary(llvm_type, "construction.union")?;

        // Only the tag and active fields form the initialized union value. Clearing
        // inactive payload storage makes small variants pay for the largest variant.
        self.store_union_tag(storage, result, variant.tag())?;

        for construction_input in construction.inputs() {
            let input = construction_input.input();

            let input_value = inputs
                .get(crate::conversion::resource_limit::<usize, _>(
                    construction_input.ordinal(),
                    bray_diagnostics::DiagnosticCodegenResource::ConstructionInputOrdinal,
                )?)
                .expect("checked MIR construction translation requires an established mapping or value");

            let ConstructionInputId::UnionPayloadField(field) = input else {
                panic!("checked MIR construction translation violated an established compiler contract");
            };

            let layout = variant
                .payload_field(field)
                .expect("checked MIR construction translation requires an established mapping or value");

            let destination = self.field_place(storage, layout)?;

            self.write_place(destination, *input_value, layout.ty())?;
        }

        self.place_value(storage, result, "construction.union.value")
    }

    pub(super) fn translate_conversion_plan(
        &mut self,
        value: BasicValueEnum<'context>,
        conversion: &SelectedConversion,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        match conversion.target() {
            ConversionTarget::CallableContract => Ok(value),
            ConversionTarget::Identity | ConversionTarget::BuiltInScalar => {
                self.convert(value, conversion.source_type(), conversion.target_type())
            }
            ConversionTarget::CVariadicPromotion => {
                let mut value = value;
                let mut source = conversion.source_type();

                // A transparent wrapper receives the promotion of the scalar that it contains.
                while let Some(CodegenTypeKind::Aggregate(fields)) = self.type_mapping(source).map(|ty| ty.kind()) {
                    value = self.layout_field_value(value, fields, 0)?;
                    source = fields[0].ty();
                }

                self.convert(value, source, conversion.target_type())
            }
            ConversionTarget::NullablePresent => self.construct_nullable_present(conversion.target_type(), value),
            ConversionTarget::Trait { .. } | ConversionTarget::TraitConstraint { .. } => {
                panic!("source conversion calls must be lowered through checked MIR outcomes before LLVM translation")
            }
            ConversionTarget::Composite(children) => {
                let target_fields = self.aggregate_fields(conversion.target_type());
                let mut result = self.unwritten_value(conversion.target_type(), "conversion.value")?;

                for (index, child) in children.iter().enumerate() {
                    let child_value = self.aggregate_field_value(value, conversion.source_type(), index)?;

                    let child_value = self.translate_conversion_plan(child_value, child)?;

                    result = self.insert_aggregate_field(result, &target_fields, index, child_value)?;
                }

                Ok(result)
            }
        }
    }
}

fn array_offset(stride: u64, index: u64) -> u64 {
    stride.checked_mul(index).expect("array element offset fits its checked layout")
}
