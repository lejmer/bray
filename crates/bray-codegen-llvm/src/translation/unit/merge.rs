use bray_codegen::CodegenFailure;
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue, PhiValue};

use super::support::{aggregate_value_length, extract_value, insert_value, llvm, undefined_value};

/// A value that several blocks provide to one block.
///
/// An aggregate merges field by field when the backend optimizes the code. LLVM can then follow the tag of an optional
/// value from the block that sets it to the check that reads it. It can't do that through a merge of whole aggregates.
pub(super) enum MergedValue<'context> {
    Whole(PhiValue<'context>),
    Fields {
        ty: BasicTypeEnum<'context>,
        fields: Vec<PhiValue<'context>>,
    },
}

impl<'context> MergedValue<'context> {
    /// Starts a merge at the builder, which stands in a block that only holds merges so far. Splitting a value only
    /// pays off when the backend optimizes the code.
    pub(super) fn new(
        builder: &Builder<'context>,
        ty: BasicTypeEnum<'context>,
        name: &str,
        split: bool,
    ) -> Result<Self, CodegenFailure> {
        if !split {
            return Ok(Self::Whole(llvm(builder.build_phi(ty, name))?));
        }

        let mut types = Vec::new();

        collect_fields(ty, &mut types);

        let fields = types
            .into_iter()
            .map(|field| llvm(builder.build_phi(field, name)))
            .collect::<Result<_, _>>()?;

        Ok(Self::Fields { ty, fields })
    }

    /// Provides the value of the block that the builder stands in.
    pub(super) fn add_incoming(
        &self,
        builder: &Builder<'context>,
        value: BasicValueEnum<'context>,
    ) -> Result<(), CodegenFailure> {
        let source = builder.get_insert_block().expect("a merged value comes from a block");

        match self {
            Self::Whole(whole) => whole.add_incoming(&[(&value, source)]),
            Self::Fields { fields, .. } => {
                let mut values = Vec::with_capacity(fields.len());

                split_value(builder, value, &mut values)?;

                for (field, value) in fields.iter().zip(&values) {
                    field.add_incoming(&[(value, source)]);
                }
            }
        }

        Ok(())
    }

    /// Returns the merged value. The builder stands behind all merges of the block.
    pub(super) fn value(&self, builder: &Builder<'context>) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        match self {
            Self::Whole(whole) => Ok(whole.as_basic_value()),
            Self::Fields { ty, fields } => join_fields(builder, *ty, &mut fields.iter()),
        }
    }
}

/// A block that several exits of a unit share, with the result in registers that they bring along.
pub(super) struct SharedExit<'context> {
    block: BasicBlock<'context>,
    result: MergedValue<'context>,
}

impl<'context> SharedExit<'context> {
    /// Creates the block. The caller completes it with the returned builder and result.
    pub(super) fn new(
        function: FunctionValue<'context>,
        name: &str,
        ty: BasicTypeEnum<'context>,
    ) -> Result<(Self, Builder<'context>, BasicValueEnum<'context>), CodegenFailure> {
        let context = function.get_type().get_context();
        let block = context.append_basic_block(function, name);
        let builder = context.create_builder();

        builder.position_at_end(block);

        let result = MergedValue::new(&builder, ty, "result", true)?;
        let value = result.value(&builder)?;

        Ok((Self { block, result }, builder, value))
    }

    /// Continues in the block from the one that the builder stands in.
    pub(super) fn enter(
        &self,
        builder: &Builder<'context>,
        value: BasicValueEnum<'context>,
    ) -> Result<(), CodegenFailure> {
        self.result.add_incoming(builder, value)?;

        llvm(builder.build_unconditional_branch(self.block))?;

        Ok(())
    }
}

pub(super) fn is_aggregate(value: BasicValueEnum<'_>) -> bool {
    matches!(value, BasicValueEnum::ArrayValue(_) | BasicValueEnum::StructValue(_))
}

/// Collects the scalars that a type consists of.
fn collect_fields<'context>(ty: BasicTypeEnum<'context>, fields: &mut Vec<BasicTypeEnum<'context>>) {
    match ty {
        BasicTypeEnum::ArrayType(array) => {
            for _ in 0..array.len() {
                collect_fields(array.get_element_type(), fields);
            }
        }
        BasicTypeEnum::StructType(structure) => {
            for field in structure.get_field_types_iter() {
                collect_fields(field, fields);
            }
        }
        scalar => fields.push(scalar),
    }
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
