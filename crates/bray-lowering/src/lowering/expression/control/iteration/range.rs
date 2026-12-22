use bray_bound_tree::{BoundExecutionSite, BoundExpressionId, IterationSourceMode, SelectedCall, StorageAccessPurpose};
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirEdge, MirImmediateValue, MirOperand, MirOperationKind, MirPlace,
    MirProjectionKind, MirStoreKind, MirTerminatorKind,
};
use bray_symbols::BorrowKind;

use super::super::super::super::LoweringError;
use super::super::super::super::block::LoweredExpression;
use super::super::super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(super) fn lower_range_iteration_source(
        &mut self,
        invocation: BoundExecutionSite,
        expression: BoundExpressionId,
        mode: IterationSourceMode,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        if mode == IterationSourceMode::Move {
            return self.lower_expression(expression, current);
        }

        let kind = match mode {
            IterationSourceMode::Shared => BorrowKind::Shared,
            IterationSourceMode::Mutable => BorrowKind::Mutable,
            IterationSourceMode::Move => return self.lower_expression(expression, current),
        };

        let plan = self.storage_access_plan(invocation, |purpose| purpose == StorageAccessPurpose::Borrow(kind));

        self.lower_materialized_access_place_with(expression, plan.access(), current, |lowerer, current, place| {
            let source = lowerer.expression_source(expression);

            Ok(LoweredExpression::continuing(current, Some(MirOperand::Copy(place)), source))
        })
    }

    pub(super) fn lower_range_next_call(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        selection: &SelectedCall,
    ) -> Result<LoweredExpression, LoweringError> {
        let receiver = selection
            .receiver()
            .unwrap_or_else(|| panic!("lowering contract violation: MissingSemanticSelection {value:?}", value = id));

        let source = self.expression_source(id);

        let (lowered, _) = self.lower_selected_receiver_input(id, receiver, current, &source)?;

        let Some(current) = lowered.block else {
            return Ok(lowered);
        };

        let operand = lowered.value.expect("range next retains its staged receiver");
        let cursor = self.staged_receiver_target(&operand, receiver.target_type());

        let result_type = self.expression_type(id);

        let join = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let result = self
            .builder
            .push_block_parameter(join, Self::retained_source(&source), result_type)?;

        let RangeStep { item, value, exhausted } = self.push_range_step(id, current, cursor, receiver.target_type())?;

        let present = self.push_nullable_present(id, item, Self::retained_source(&source), value, result_type)?;

        self.builder.set_terminator(
            item,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(join, [present])),
        );

        let absent = Self::immediate_operand(result_type, MirImmediateValue::NullableAbsent);

        self.builder.set_terminator(
            exhausted,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(join, [absent])),
        );

        Ok(LoweredExpression::continuing(join, Some(MirOperand::Value(result)), source))
    }

    /// Ends a block by taking the next item of a range. The item goes to one block and the end of the range to another.
    pub(super) fn push_range_step(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        cursor: MirPlace,
        cursor_type: bray_symbols::TypeId,
    ) -> Result<RangeStep, LoweringError> {
        let element_type = self
            .input
            .available_compiler_known_symbols()
            .unary_representation_argument(self.input.semantic_values(), RepresentationRole::Range, cursor_type)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingSemanticSelection {value:?}", value = id));

        let source = self.expression_source(id);
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        // Source can't name the bounds of a range. Its representation is a pair of them.
        let [next, end] = [0, 1]
            .map(|bound| Self::retained_place(&cursor).project(MirProjectionKind::TupleField(bound), element_type));

        let present = self.push_typed_value_operation(
            id,
            current,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::LessThan,
                left: MirOperand::Copy(Self::retained_place(&next)),
                right: MirOperand::Copy(end),
            },
            boolean,
        )?;

        let (item, exhausted) = self.branch_on_boolean(current, &source, present)?;

        let value = self.materialize_synthetic_place(
            item,
            Self::retained_source(&source),
            MirOperand::Copy(Self::retained_place(&next)),
            element_type,
        )?;

        // The item is below the end, so the next one fits its type.
        let following = self.push_typed_value_operation(
            id,
            item,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Add,
                left: MirOperand::Copy(Self::retained_place(&value)),
                right: crate::operand::integer_constant(self.input.semantic_values(), element_type, 1)?,
            },
            element_type,
        )?;

        self.builder.push_operation(
            item,
            source,
            MirOperationKind::Store {
                kind: MirStoreKind::Assign,
                destination: next,
                value: following,
            },
            None,
        )?;

        Ok(RangeStep { item, value: MirOperand::Copy(value), exhausted })
    }

    pub(super) fn is_range_type(&self, ty: bray_symbols::TypeId) -> bool {
        let data = self.input.semantic_values().type_data(ty);

        let bray_symbols::TypeData::Named { definition, .. } = data else {
            return false;
        };

        let role = match definition {
            bray_symbols::NamedTypeSymbolId::Struct(definition) => {
                self.input.available_compiler_known_symbols().symbol_representation(*definition)
            }
            bray_symbols::NamedTypeSymbolId::Union(definition) => {
                self.input.available_compiler_known_symbols().symbol_representation(*definition)
            }
        };

        role == Some(RepresentationRole::Range)
    }
}

pub(super) const fn is_range_iterate_hook(hook: Option<ImplementationHook>) -> bool {
    matches!(
        hook,
        Some(ImplementationHook::RangeSharedIterate | ImplementationHook::RangeMoveIterate)
    )
}

/// Where control goes after a step through a range.
pub(super) struct RangeStep {
    /// Reached with the next item.
    pub(super) item: MirBlockId,
    /// The item, which only its own block sets.
    pub(super) value: MirOperand,
    /// Reached when the range has no items left.
    pub(super) exhausted: MirBlockId,
}
