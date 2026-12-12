use bray_bound_tree::{BoundExpressionId, BoundStructuredExpression, ConstructionInputId, ConstructionTarget};
use bray_ir::{
    MirBlockId, MirBlockKind, MirCall, MirCallReportEdge, MirConstruction, MirConstructionInput, MirEdge, MirOperand,
    MirOperationKind, MirPanicCause, MirTerminatorKind,
};
use bray_symbols::TypeId;

use super::super::super::LoweringError;
use super::super::super::block::LoweredExpression;
use super::super::super::lowerer::{CatchTarget, Lowerer};

/// Identifies the established report and cancellation boundary of one checked operation.
#[derive(Clone, Copy)]
pub(in crate::lowering) enum CallOutcome {
    /// The selected source invocation owns its report and cancellation semantics.
    Selected,
    /// Independent runtime work can report panic without entering current-run cancellation.
    Runtime,
}

impl Lowerer<'_> {
    pub(super) fn lower_assertion(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let Some(condition_id) = expression.operands().first().copied() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let condition = self.lower_expression(condition_id, current)?;

        let Some(current) = condition.block else {
            return Ok(condition);
        };

        let Some(condition) = condition.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = condition_id
            );
        };

        let source = self.source(expression.origin());
        let result_type = self.expression_type(id);

        match self.known_condition(&condition) {
            Some(true) => {
                return Ok(LoweredExpression::continuing(
                    current,
                    Some(self.unit_operand(result_type)),
                    source,
                ));
            }
            Some(false) => {
                self.finish_assertion_failure(id, Some(expression), current, &source)?;

                return Ok(LoweredExpression::terminated(source));
            }
            None => {}
        }

        let (success, failure) = self.branch_on_assertion(current, &source, condition)?;

        self.finish_assertion_failure(id, Some(expression), failure, &source)?;

        Ok(LoweredExpression::continuing(
            success,
            Some(self.unit_operand(result_type)),
            source,
        ))
    }

    pub(in crate::lowering) fn branch_on_boolean(
        &mut self,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        condition: MirOperand,
    ) -> Result<(MirBlockId, MirBlockId), LoweringError> {
        let kind = self.builder.block_kind(current);

        let success = self.builder.push_block(Self::retained_source(source), kind)?;

        let failure = self.builder.push_block(Self::retained_source(source), kind)?;

        self.builder.set_terminator(
            current,
            Self::retained_source(source),
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(success, []),
                else_edge: MirEdge::new(failure, []),
            },
        );

        Ok((success, failure))
    }

    /// Branches on a condition that must hold for the body to go on, which the body check may prove.
    pub(in crate::lowering) fn branch_on_assertion(
        &mut self,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        condition: MirOperand,
    ) -> Result<(MirBlockId, MirBlockId), LoweringError> {
        let branches = self.branch_on_boolean(current, source, condition)?;

        self.builder.mark_asserted_check(current);

        Ok(branches)
    }

    pub(in crate::lowering) fn finish_assertion_failure(
        &mut self,
        id: BoundExpressionId,
        expression: Option<&BoundStructuredExpression>,
        failure: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
    ) -> Result<(), LoweringError> {
        let (failure, message) = match expression.and_then(|expression| expression.operands().get(1).copied()) {
            Some(message) => {
                let lowered = self.lower_expression(message, failure)?;

                let Some(failure) = lowered.block else {
                    return Ok(());
                };

                let Some(message) = lowered.value else {
                    panic!("lowering contract violation: MissingOperationResult {value:?}", value = message);
                };

                (failure, Some(message))
            }
            None => (failure, None),
        };

        self.finish_assertion_report(id, failure, source, message)
    }

    /// Panics from `failure` with an assertion report carrying `message`.
    pub(in crate::lowering) fn finish_assertion_report(
        &mut self,
        exit: impl Into<bray_bound_tree::AnyBoundNodeId>,
        failure: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        message: Option<bray_ir::MirOperand>,
    ) -> Result<(), LoweringError> {
        let report_type = self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

        let exit = exit.into();

        let report = self.push_panic_report(exit, failure, source, MirPanicCause::Assertion(message), report_type)?;

        self.finish_panic_to_active_catch(failure, source, report, report_type)
    }

    /// Returns the string operand of a contract assertion message.
    pub(in crate::lowering) fn assertion_message(
        &self,
        message: Option<bray_symbols::ConstantValueId>,
    ) -> Result<Option<bray_ir::MirOperand>, LoweringError> {
        message
            .map(|value| {
                Ok(bray_ir::MirOperand::Constant {
                    value,
                    ty: self.representation_type(bray_compiler_known::RepresentationRole::String)?,
                })
            })
            .transpose()
    }

    pub(super) fn lower_panic(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let [message_id] = expression.operands() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let message = self.lower_expression(*message_id, current)?;

        let Some(current) = message.block else {
            return Ok(message);
        };

        let Some(message) = message.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = *message_id
            );
        };

        let source = self.source(expression.origin());

        let report_type = self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

        let report = self.push_panic_report(id, current, &source, MirPanicCause::Message(message), report_type)?;

        self.finish_panic_to_active_catch(current, &source, report, report_type)?;

        Ok(LoweredExpression::terminated(source))
    }

    pub(super) fn lower_catch(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let result_type = self.expression_type(id);
        let arguments = self.named_type_arguments(result_type);

        let [success_type, report_type] = arguments.as_slice() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let source = self.source(expression.origin());

        let success = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let success_value =
            self.builder
                .push_block_parameter(success, Self::retained_source(&source), *success_type)?;

        let handler = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let report = self
            .builder
            .push_block_parameter(handler, Self::retained_source(&source), *report_type)?;

        let join = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let result = self
            .builder
            .push_block_parameter(join, Self::retained_source(&source), result_type)?;

        let reports = self.allocate_pending_reports(current, &source)?;

        self.catch_targets.push(CatchTarget {
            block: handler,
            success,
            reports: reports.clone(),
            report_type: *report_type,
            scope_depth: self.active_scopes.len(),
        });

        let completion = self.lower_catch_operand(id, expression, current, success, *success_type);

        self.catch_targets.pop();

        let completion = completion?;

        if let Some(block) = completion.block {
            let value = completion.value.unwrap_or_else(|| self.unit_operand(*success_type));

            self.builder.set_terminator(
                block,
                Self::retained_source(&source),
                MirTerminatorKind::Goto(MirEdge::new(success, [value])),
            );
        }

        let mut success_result = Some(MirOperand::Value(success_value));

        let success = self.forward_cleanup_incidents(success, &source, &reports, &mut success_result)?;

        let success_result = self.construct_result(
            success,
            &source,
            result_type,
            true,
            success_result.expect("successful catch retains its value"),
        )?;

        self.builder.set_terminator(
            success,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(join, [success_result])),
        );

        let error_result = self.construct_result(handler, &source, result_type, false, MirOperand::Value(report))?;

        self.builder.set_terminator(
            handler,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(join, [error_result])),
        );

        self.finish_result_join(current, join, result, source)
    }

    fn lower_catch_operand(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
        success: MirBlockId,
        success_type: TypeId,
    ) -> Result<LoweredExpression, LoweringError> {
        match (expression.operands(), expression.blocks()) {
            ([operand], []) => self.lower_expression(*operand, current),
            ([], [block]) => {
                self.lower_yielding_block(*block, current, success, success_type, self.active_scopes.len(), None)
            }
            _ => panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id),
        }
    }

    pub(in crate::lowering) fn push_panic_report(
        &mut self,
        exit: impl Into<bray_bound_tree::AnyBoundNodeId>,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        cause: MirPanicCause,
        report_type: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let commit = self.builder.push_operation(
            current,
            Self::retained_source(source),
            MirOperationKind::PanicReport(cause),
            Some(report_type),
        )?;

        Ok(commit.result().map(MirOperand::Value).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = exit.into()
            )
        }))
    }

    pub(in crate::lowering) fn finish_panic_to_active_catch(
        &mut self,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        report: MirOperand,
        report_type: TypeId,
    ) -> Result<(), LoweringError> {
        let target = self
            .catch_targets
            .last()
            .map(|target| (target.block, target.report_type, target.scope_depth));

        let (catch, expected_report_type, scope_depth) =
            target.map_or((None, report_type, 0), |(block, ty, depth)| (Some(block), ty, depth));

        if report_type != expected_report_type {
            panic!(
                "lowering panic contract violated at {source:?}: report type {report_type:?} does not match catch type {expected_report_type:?}"
            );
        }

        self.finish_panic(current, source, report, report_type, catch, scope_depth)
    }

    pub(in crate::lowering) fn finish_typed_call_panic_check(
        &mut self,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        value: &MirOperand,
        result_type: TypeId,
        accepted_owner: Option<TypeId>,
        outcome_kind: CallOutcome,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let call = match self.builder.last_operation(current).map(|operation| operation.kind()) {
            Some(MirOperationKind::Call(call)) => Some(call),
            _ => None,
        };

        let selected = matches!(outcome_kind, CallOutcome::Selected);
        let unwinds = !call.is_some_and(MirCall::has_non_unwinding_invocation);

        // A runtime protocol panics on its own and never enters the cancellation of this run.
        let cancels = selected && call.is_none_or(MirCall::may_enter_current_run_cancellation);
        let reports = selected && call.is_none_or(MirCall::may_report_completion);

        // The view shares immutable collection paths while failure handlers are constructed.
        let collection = reports.then(|| self.report_collection().clone());

        if !unwinds {
            let mut value = Some(Self::retained_operand(value));

            let block = match collection {
                Some(collection) => {
                    collection.check_completed_report(&mut self.builder, current, source, &mut value)?
                }
                None => current,
            };

            return Ok((block, value.expect("normal invocation retains its result")));
        }

        let report_type = self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

        let completed = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let result = self
            .builder
            .push_block_parameter(completed, Self::retained_source(source), result_type)?;

        let panicked = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let storage = self.builder.push_storage(
            Self::retained_source(source),
            bray_ir::MirStorageKind::Temporary,
            report_type,
        )?;

        let report = bray_ir::MirPlace::new(storage, [], report_type);

        let edge = MirEdge::new(completed, [Self::retained_operand(value)]);

        let reported = collection
            .map(|collection| collection.report_edge(&mut self.builder, source, &edge).map(Box::new))
            .transpose()?;

        let cancelled = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let returned_input = self
            .builder
            .last_operation(current)
            .and_then(|operation| operation.kind().returned_input())
            .map(bray_ir::MirPlace::storage);

        self.builder.set_terminator(
            current,
            Self::retained_source(source),
            MirTerminatorKind::CheckCallOutcome {
                completed: edge,
                reported,
                panicked: MirCallReportEdge::new(MirEdge::new(panicked, []), Self::retained_place(&report)),
                cancelled: MirCallReportEdge::new(MirEdge::new(cancelled, []), Self::retained_place(&report)),
                returned_input,
            },
        );

        if let Some(ty) = accepted_owner {
            self.discharge_outgoing_owner(panicked, source, ty)?;

            if cancels {
                self.discharge_outgoing_owner(cancelled, source, ty)?;
            }
        }

        self.finish_panic_to_active_catch(
            panicked,
            source,
            MirOperand::Move(Self::retained_place(&report)),
            report_type,
        )?;

        if cancels {
            self.finish_cancellation(cancelled, source, Some(MirOperand::Move(report)))?;
        } else {
            self.builder
                .set_terminator(cancelled, Self::retained_source(source), MirTerminatorKind::Unreachable);
        }

        Ok((completed, MirOperand::Value(result)))
    }

    pub(in crate::lowering) fn construct_result(
        &mut self,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        result_type: TypeId,
        success: bool,
        value: MirOperand,
    ) -> Result<MirOperand, LoweringError> {
        let representation = self.result_representation();

        let (variant, field) = if success {
            (representation.success_variant, representation.success_field)
        } else {
            (representation.error_variant, representation.error_field)
        };

        let commit = self.builder.push_operation(
            current,
            Self::retained_source(source),
            MirOperationKind::Construct(MirConstruction::new(
                ConstructionTarget::UnionVariant(variant),
                [MirConstructionInput::new(
                    ConstructionInputId::UnionPayloadField(field),
                    0,
                    value,
                )],
            )),
            Some(result_type),
        )?;

        Ok(commit
            .result()
            .map(MirOperand::Value)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingOperationResult {value:?}", value = source)))
    }
}
