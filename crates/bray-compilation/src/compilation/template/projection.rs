use bray_binder::BindingQueryContext;
use bray_bound_tree::{CheckedTemplateNodeId, CheckedTemplateOperation, StorageProjection};
use bray_symbols::{
    AnySymbolId, ConstantBinaryOperation, ConstantTermData, ConstantValueData, ConstantValueKind, SymbolOrdinal, TypeId,
};

use super::build::SourceTemplateBuilder;
use crate::fact::FactQueryError;

/// One step from a value or a place to a part of it.
#[derive(Clone, Copy)]
pub(super) enum Part {
    Member(AnySymbolId),
    TupleElement(SymbolOrdinal),
    NullableValue,
    Element(CheckedTemplateNodeId),
    Elements {
        lower: Option<CheckedTemplateNodeId>,
        upper: Option<CheckedTemplateNodeId>,
    },
}

impl Part {
    /// Selects this part of `subject`.
    pub(super) const fn of(self, subject: CheckedTemplateNodeId) -> CheckedTemplateOperation {
        match self {
            Self::Member(member) => CheckedTemplateOperation::Project { subject, member },
            Self::TupleElement(index) => CheckedTemplateOperation::TupleElement { subject, index },
            Self::NullableValue => CheckedTemplateOperation::NullableValue { subject },
            Self::Element(index) => CheckedTemplateOperation::Index { call: None, subject, index },
            Self::Elements { lower, upper } => CheckedTemplateOperation::Slice { call: None, subject, lower, upper },
        }
    }
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(super) fn integer_node(&mut self, ty: TypeId, value: u64) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let value = self.context.semantic_values().intern_constant_value(ConstantValueData::new(
            ty,
            ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(value)),
        ))?;

        let term = self
            .context
            .semantic_values()
            .intern_constant_term(ConstantTermData::Value(value))?;

        Ok(self.push_node(CheckedTemplateOperation::Constant { term, usage: Default::default() }, ty))
    }

    /// Returns the part of a value of type `owner` that a planned access selects.
    pub(super) fn storage_part(
        &mut self,
        owner: TypeId,
        projection: StorageProjection,
    ) -> Result<Part, FactQueryError> {
        Ok(match projection {
            StorageProjection::ProductField(field) => Part::Member(field.into()),
            StorageProjection::ActiveUnionPayloadField { field, .. } => Part::Member(field.into()),
            StorageProjection::TupleElement(index) => Part::TupleElement(index),
            StorageProjection::NullableValue => Part::NullableValue,
            StorageProjection::Element(index) => Part::Element(self.operand(index)?),
            projection @ (StorageProjection::ElementFromStart(index) | StorageProjection::ElementFromEnd(index)) => {
                let ty = self
                    .context
                    .compilation()
                    .target_property_type(bray_target::TargetPropertyKind::ScalarUsize)?;

                let mut index = self.integer_node(ty, u64::from(index.raw()))?;

                if matches!(projection, StorageProjection::ElementFromEnd(_)) {
                    let source_type = self.context.semantic_values().unborrowed_type(owner);
                    let data = self.context.semantic_values().type_data(source_type);

                    let bray_symbols::TypeData::Array { length, .. } = data else {
                        panic!("checked finite array projection retains its length");
                    };

                    let length = self.push_node(
                        CheckedTemplateOperation::Constant { term: *length, usage: Default::default() },
                        ty,
                    );

                    let remaining = self.push_node(
                        CheckedTemplateOperation::Binary {
                            operation: ConstantBinaryOperation::Subtract,
                            left: length,
                            right: index,
                        },
                        ty,
                    );

                    let one = self.integer_node(ty, 1)?;

                    index = self.push_node(
                        CheckedTemplateOperation::Binary {
                            operation: ConstantBinaryOperation::Subtract,
                            left: remaining,
                            right: one,
                        },
                        ty,
                    );
                }

                Part::Element(index)
            }
            StorageProjection::OwnedTarget
            | StorageProjection::AnyElement
            | StorageProjection::ElementFromInput(_)
            | StorageProjection::AddressTarget
            | StorageProjection::AddressElement(_)
            | StorageProjection::AddressRange { .. }
            | StorageProjection::UninitPayload
            | StorageProjection::SliceRange { .. } => {
                panic!("admitted value projection stays within its inline state");
            }
        })
    }
}
