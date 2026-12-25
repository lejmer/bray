use bray_bound_tree::{
    BoundCallResult, BoundExpression, BoundExpressionId, BoundOperator, BoundStructuredExpressionKind,
    CheckedMemoryOperation, CheckedMemoryOperationKind, SelectedCall, SemanticSelection,
};
use bray_compiler_known::ImplementationHook;
use bray_ir::{MirOperand, MirOperationKind, MirPlace, MirStorageKind, MirStoreKind};
use bray_symbols::TypeId;

use super::super::super::LoweringError;
use super::super::super::block::LoweredExpression;
use super::super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(in crate::lowering) fn later_evaluation_may_change_block(
        &self,
        expressions: impl IntoIterator<Item = BoundExpressionId>,
    ) -> bool {
        let mut pending = expressions.into_iter().collect::<Vec<_>>();

        while let Some(expression) = pending.pop() {
            let bound = self.input.unit().view().expression(expression).unwrap_or_else(|| {
                panic!("lowering contract violation: MissingBoundNode {value:?}", value = expression)
            });

            let changes_block = match bound {
                BoundExpression::Binary(binary) => {
                    matches!(binary.operator(), BoundOperator::LogicalAnd | BoundOperator::LogicalOr)
                }
                BoundExpression::Structured(structured) => !matches!(
                    structured.kind(),
                    BoundStructuredExpressionKind::Unit
                        | BoundStructuredExpressionKind::Absence
                        | BoundStructuredExpressionKind::Tuple
                        | BoundStructuredExpressionKind::Array
                        | BoundStructuredExpressionKind::RepeatedArray
                        | BoundStructuredExpressionKind::Range
                        | BoundStructuredExpressionKind::Borrow
                ),
                BoundExpression::Block(_)
                | BoundExpression::Await(_)
                | BoundExpression::Assignment(_)
                | BoundExpression::ControlTransfer(_)
                | BoundExpression::For(_)
                | BoundExpression::Match(_)
                | BoundExpression::Generator(_) => true,
                _ => false,
            };

            // MIR values are block-local. Earlier operands must survive every later branch, not only a checked call.
            if changes_block {
                return true;
            }

            let may_change_block = match self.input.semantic_selections().expression(expression) {
                Some(SemanticSelection::Call(selection)) => self.call_may_change_block(expression, selection),
                Some(SemanticSelection::Operation(operation)) => {
                    let constructs = matches!(operation, bray_bound_tree::SelectedOperation::Construction(_))
                        || matches!(operation, bray_bound_tree::SelectedOperation::Member(member)
                            if matches!(member.member(), bray_symbols::AnySymbolId::UnionVariant(_)));

                    // Admission can split the block even when packing the value cannot panic.
                    operation.may_propagate_synchronous_panic(
                        bound,
                        self.input.unit().key().kind().uses_machine_arithmetic(),
                    ) || constructs && self.requires_outgoing_admission(self.expression_type(expression))
                }
                Some(SemanticSelection::Iteration(selection)) => !matches!(
                    self.input
                        .available_compiler_known_symbols()
                        .symbol_implementation(selection.iterate().definition().symbol()),
                    Some(ImplementationHook::RangeSharedIterate | ImplementationHook::RangeMoveIterate)
                ),
                Some(
                    SemanticSelection::Reference(_)
                    | SemanticSelection::CallableReference(_)
                    | SemanticSelection::StaticReference(_)
                    | SemanticSelection::ScopedUse(_)
                    | SemanticSelection::Propagation(_),
                )
                | None => false,
            };

            if may_change_block {
                return true;
            }

            pending.extend(bound.child_expressions());
        }

        false
    }

    /// Whether the evaluation of a call can go on in another block than the one it starts in.
    fn call_may_change_block(&self, expression: BoundExpressionId, selection: &SelectedCall) -> bool {
        if selection.evaluates_defaults() {
            return true;
        }

        match self.input.memory_operation(expression).map(CheckedMemoryOperation::kind) {
            Some(CheckedMemoryOperationKind::InlineAssembly { labels, .. }) => labels.is_some(),
            Some(kind) => kind.requires_checked_outcome() || kind.releases_buffer(),
            // Only a compiler-provided function that can neither fail nor create a future is lowered as plain operations.
            None => {
                selection.implementation_hook().is_none()
                    || !matches!(selection.resolution().result(), BoundCallResult::Immediate(_))
                    || selection.may_enter_current_run_cancellation()
            }
        }
    }

    pub(in crate::lowering) fn materialize_temporary(
        &mut self,
        expression: BoundExpressionId,
        lowered: LoweredExpression,
    ) -> Result<LoweredExpression, LoweringError> {
        let ty = self.expression_type(expression);

        self.materialize_temporary_when(expression, lowered, ty, false)
    }

    pub(in crate::lowering) fn materialize_for_later_evaluation(
        &mut self,
        expression: BoundExpressionId,
        lowered: LoweredExpression,
    ) -> Result<LoweredExpression, LoweringError> {
        let ty = self.expression_type(expression);

        self.materialize_temporary_when(expression, lowered, ty, true)
    }

    pub(in crate::lowering) fn materialize_typed_for_later_evaluation(
        &mut self,
        expression: BoundExpressionId,
        lowered: LoweredExpression,
        ty: TypeId,
    ) -> Result<LoweredExpression, LoweringError> {
        self.materialize_temporary_when(expression, lowered, ty, true)
    }

    fn materialize_temporary_when(
        &mut self,
        expression: BoundExpressionId,
        lowered: LoweredExpression,
        ty: TypeId,
        required: bool,
    ) -> Result<LoweredExpression, LoweringError> {
        let Some(current) = lowered.block else {
            return Ok(lowered);
        };

        let Some(value) = lowered.value else {
            return Ok(lowered);
        };

        let temporary = self.input.temporary_storage(expression, ty);

        let Some(temporary) = temporary else {
            if required {
                let place =
                    self.materialize_synthetic_place(current, Self::retained_source(&lowered.source), value, ty)?;

                return Ok(LoweredExpression::continuing(
                    current,
                    Some(MirOperand::Move(place)),
                    lowered.source,
                ));
            }

            return Ok(LoweredExpression::continuing(current, Some(value), lowered.source));
        };

        let requires_lifecycle_storage = self.input.requires_lifecycle_storage(temporary);

        if !required && !requires_lifecycle_storage {
            return Ok(LoweredExpression::continuing(current, Some(value), lowered.source));
        }

        let origin = self
            .input
            .unit()
            .view()
            .expression(expression)
            .map(BoundExpression::origin)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = expression));

        let place = self.place_for_identity(temporary, ty, origin)?;

        if value.reads_from(&place) {
            self.initialized_temporaries.insert(temporary);

            return Ok(LoweredExpression::continuing(current, Some(value), lowered.source));
        }

        self.builder.push_operation(
            current,
            Self::retained_source(&lowered.source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: place.clone(),
                value,
            },
            None,
        )?;

        self.initialized_temporaries.insert(temporary);

        Ok(LoweredExpression::continuing(
            current,
            Some(MirOperand::Move(place)),
            lowered.source,
        ))
    }

    pub(in crate::lowering) fn materialize_synthetic_place(
        &mut self,
        current: bray_ir::MirBlockId,
        source: bray_ir::MirSourceAnchor,
        value: MirOperand,
        ty: TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let storage = self
            .builder
            .push_storage(Self::retained_source(&source), MirStorageKind::Temporary, ty)?;

        let place = MirPlace::new(storage, [], ty);

        self.builder.push_operation(
            current,
            Self::retained_source(&source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: place.clone(),
                value,
            },
            None,
        )?;

        Ok(place)
    }
}
