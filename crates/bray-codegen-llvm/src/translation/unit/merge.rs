use bray_codegen::CodegenFailure;
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue, PhiValue};

use super::support::{aggregate_value_length, extract_value, insert_value, llvm, undefined_value};

/// A value that several blocks provide to one block.
///
/// An aggregate merges field by field. LLVM can then follow the tag of an optional value from the block that sets it to
/// the check that reads it. It can't do that through a merge of whole aggregates.
pub(super) struct MergedValue<'context> {
    ty: BasicTypeEnum<'context>,
    fields: Vec<PhiValue<'context>>,
}

impl<'context> MergedValue<'context> {
    /// Starts a merge at the builder, which stands in a block that only holds merges so far.
    pub(super) fn new(
        builder: &Builder<'context>,
        ty: BasicTypeEnum<'context>,
        name: &str,
    ) -> Result<Self, CodegenFailure> {
        let mut fields = Vec::new();

        add_field_merges(builder, ty, name, &mut fields)?;

        Ok(Self { ty, fields })
    }

    /// Provides the value of the block that the builder stands in.
    pub(super) fn add_incoming(
        &self,
        builder: &Builder<'context>,
        value: BasicValueEnum<'context>,
    ) -> Result<(), CodegenFailure> {
        let mut values = Vec::with_capacity(self.fields.len());

        split_value(builder, value, &mut values)?;

        let source = builder.get_insert_block().expect("a merged value comes from a block");

        for (field, value) in self.fields.iter().zip(&values) {
            field.add_incoming(&[(value, source)]);
        }

        Ok(())
    }

    /// Returns the merged value. The builder stands behind all merges of the block.
    pub(super) fn value(&self, builder: &Builder<'context>) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        join_fields(builder, self.ty, &mut self.fields.iter())
    }
}

/// The one block of a unit that returns an aggregate in registers.
///
/// All exits go through it, so that a caller which inlines the unit also gets the result field by field.
pub(super) struct AggregateReturn<'context> {
    block: BasicBlock<'context>,
    result: MergedValue<'context>,
}

impl<'context> AggregateReturn<'context> {
    fn new(function: FunctionValue<'context>, ty: BasicTypeEnum<'context>) -> Result<Self, CodegenFailure> {
        let context = function.get_type().get_context();
        let block = context.append_basic_block(function, "return");
        let builder = context.create_builder();

        builder.position_at_end(block);

        let result = MergedValue::new(&builder, ty, "return.value")?;
        let value = result.value(&builder)?;

        llvm(builder.build_return(Some(&value)))?;

        Ok(Self { block, result })
    }
}

/// Returns a result in registers from the block that the builder stands in.
pub(super) fn return_result<'context>(
    builder: &Builder<'context>,
    function: FunctionValue<'context>,
    shared: &mut Option<AggregateReturn<'context>>,
    value: BasicValueEnum<'context>,
) -> Result<(), CodegenFailure> {
    if !is_aggregate(value) {
        llvm(builder.build_return(Some(&value)))?;

        return Ok(());
    }

    let shared = match shared {
        Some(shared) => shared,
        None => shared.insert(AggregateReturn::new(function, value.get_type())?),
    };

    shared.result.add_incoming(builder, value)?;

    llvm(builder.build_unconditional_branch(shared.block))?;

    Ok(())
}

fn is_aggregate(value: BasicValueEnum<'_>) -> bool {
    matches!(value, BasicValueEnum::ArrayValue(_) | BasicValueEnum::StructValue(_))
}

fn add_field_merges<'context>(
    builder: &Builder<'context>,
    ty: BasicTypeEnum<'context>,
    name: &str,
    fields: &mut Vec<PhiValue<'context>>,
) -> Result<(), CodegenFailure> {
    match ty {
        BasicTypeEnum::ArrayType(array) => {
            for _ in 0..array.len() {
                add_field_merges(builder, array.get_element_type(), name, fields)?;
            }
        }
        BasicTypeEnum::StructType(structure) => {
            for field in structure.get_field_types_iter() {
                add_field_merges(builder, field, name, fields)?;
            }
        }
        scalar => fields.push(llvm(builder.build_phi(scalar, name))?),
    }

    Ok(())
}

fn split_value<'context>(
    builder: &Builder<'context>,
    value: BasicValueEnum<'context>,
    fields: &mut Vec<BasicValueEnum<'context>>,
) -> Result<(), CodegenFailure> {
    if !is_aggregate(value) {
        fields.push(value);

        return Ok(());
    }

    for index in 0..aggregate_value_length(value) {
        split_value(builder, extract_value(builder, value, index)?, fields)?;
    }

    Ok(())
}

fn join_fields<'context>(
    builder: &Builder<'context>,
    ty: BasicTypeEnum<'context>,
    fields: &mut std::slice::Iter<'_, PhiValue<'context>>,
) -> Result<BasicValueEnum<'context>, CodegenFailure> {
    let parts = match ty {
        BasicTypeEnum::ArrayType(array) => vec![array.get_element_type(); array.len() as usize],
        BasicTypeEnum::StructType(structure) => structure.get_field_types(),
        _ => {
            return Ok(fields
                .next()
                .expect("a merge has one phi for each scalar of its type")
                .as_basic_value());
        }
    };

    let mut value = undefined_value(ty);

    for (index, part) in parts.into_iter().enumerate() {
        let field = join_fields(builder, part, fields)?;

        value = insert_value(builder, value, field, index)?;
    }

    Ok(value)
}
