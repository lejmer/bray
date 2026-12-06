use bray_bound_tree::{
    BoundExpressionId, BoundStructuredExpression, ConstructionInputId, ConstructionTarget,
};
use bray_ir::{
    MirBlockId, MirBlockKind, MirCallFailureEdge, MirConstruction, MirConstructionInput, MirEdge,
    MirOperand, MirOperationKind, MirPanicCause, MirTerminatorKind,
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
            panic!(
                "lowering contract violation: UnsupportedExpression {value:?}",
                value = id
            );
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

        match self.known_condition(condition_id, &condition) {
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

        let (success, failure) = self.branch_on_boolean(current, &source, condition)?;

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

        let success = self
            .builder
            .push_block(Self::retained_source(source), kind)?;

        let failure = self
            .builder
            .push_block(Self::retained_source(source), kind)?;

        self.set_terminator(
            current,
            Self::retained_source(source),
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(success, []),
                else_edge: MirEdge::new(failure, []),
            },
        )?;

        Ok((success, failure))
    }

    pub(in crate::lowering) fn finish_assertion_failure(
        &mut self,
        id: BoundExpressionId,
        expression: Option<&BoundStructuredExpression>,
        failure: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
    ) -> Result<(), LoweringError> {
        let (failure, message) =
            match expression.and_then(|expression| expression.operands().get(1).copied()) {
                Some(message) => {
                    let lowered = self.lower_expression(message, failure)?;

                    let Some(failure) = lowered.block else {
                        return Ok(());
                    };

                    let Some(message) = lowered.value else {
                        panic!(
                            "lowering contract violation: MissingOperationResult {value:?}",
                            value = message
                        );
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
        let report_type =
            self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

        let exit = exit.into();

        let report = self.push_panic_report(
            exit,
            failure,
            source,
            MirPanicCause::Assertion(message),
            report_type,
        )?;

        self.finish_panic_to_active_catch(exit, failure, source, report, report_type)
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
            panic!(
                "lowering contract violation: UnsupportedExpression {value:?}",
                value = id
            );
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

        let report_type =
            self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

        let report = self.push_panic_report(
            id,
            current,
            &source,
            MirPanicCause::Message(message),
            report_type,
        )?;

        self.finish_panic_to_active_catch(id, current, &source, report, report_type)?;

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
            panic!(
                "lowering contract violation: UnsupportedExpression {value:?}",
                value = id
            );
        };

        let source = self.source(expression.origin());

        let success = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let success_value = self.builder.push_block_parameter(
            success,
            Self::retained_source(&source),
            *success_type,
        )?;

        let handler = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let report = self.builder.push_block_parameter(
            handler,
            Self::retained_source(&source),
            *report_type,
        )?;

        let join = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let result =
            self.builder
                .push_block_parameter(join, Self::retained_source(&source), result_type)?;

        let reports = self.allocate_pending_reports(current, &source, Some(id))?;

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
            let value = completion
                .value
                .unwrap_or_else(|| self.unit_operand(*success_type));

            self.set_terminator(
                block,
                Self::retained_source(&source),
                MirTerminatorKind::Goto(MirEdge::new(success, [value])),
            )?;
        }

        let mut success_result = Some(MirOperand::Value(success_value));

        let success = if let Some(reports) = &reports {
            self.forward_cleanup_incidents(success, &source, reports, &mut success_result)?
        } else {
            success
        };

        let success_result = self.construct_result(
            success,
            &source,
            result_type,
            true,
            success_result.expect("successful catch retains its value"),
        )?;

        self.set_terminator(
            success,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(join, [success_result])),
        )?;

        let error_result = self.construct_result(
            handler,
            &source,
            result_type,
            false,
            MirOperand::Value(report),
        )?;

        self.set_terminator(
            handler,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(join, [error_result])),
        )?;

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
            ([], [block]) => self.lower_yielding_block(
                *block,
                current,
                success,
                success_type,
                self.active_scopes.len(),
                None,
            ),
            _ => panic!(
                "lowering contract violation: UnsupportedExpression {value:?}",
                value = id
            ),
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
        let commit = self.push_operation(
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
        exit: impl Into<bray_bound_tree::AnyBoundNodeId>,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        report: MirOperand,
        report_type: TypeId,
    ) -> Result<(), LoweringError> {
        let exit = exit.into();

        let target = self
            .catch_targets
            .last()
            .map(|target| (target.block, target.report_type, target.scope_depth));

        let (catch, expected_report_type, scope_depth) = target
            .map_or((None, report_type, 0), |(block, ty, depth)| {
                (Some(block), ty, depth)
            });

        if report_type != expected_report_type {
            panic!(
                "lowering panic contract violated at {exit:?}: report type {report_type:?} does not match catch type {expected_report_type:?}"
            );
        }

        self.finish_panic(
            current,
            source,
            report,
            report_type,
            catch,
            scope_depth,
            exit,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "typed call completion retains execution identity, result type, accepted owner, and outcome"
    )]
    pub(in crate::lowering) fn finish_typed_call_panic_check(
        &mut self,
        occurrence: impl Into<bray_bound_tree::BoundExecutionSite>,
        current: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        value: &MirOperand,
        result_type: TypeId,
        accepted_owner: Option<TypeId>,
        outcome_kind: CallOutcome,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let occurrence = occurrence.into();
        let exit = occurrence.node();

        // The view shares immutable collection paths while failure handlers are constructed.
        let outcome = matches!(outcome_kind, CallOutcome::Selected)
            .then(|| self.completion_report_outcome(occurrence))
            .flatten()
            .cloned();

        if matches!(self.builder.last_operation(current).map(|operation| operation.kind()),
            Some(MirOperationKind::Call(call)) if call.has_non_unwinding_invocation())
        {
            let mut value = Some(Self::retained_operand(value));

            let block = match outcome {
                Some(outcome) => {
                    outcome.take_completed_report(&mut self.builder, current, source, &mut value)?
                }
                None => current,
            };

            return Ok((block, value.expect("normal invocation retains its result")));
        }

        let report_type =
            self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

        let completed = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let result = self.builder.push_block_parameter(
            completed,
            Self::retained_source(source),
            result_type,
        )?;

        let panicked = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let report = match &outcome {
            Some(outcome) => outcome.incoming_report(&mut self.builder, source)?,
            None => {
                let storage = self.builder.push_storage(
                    Self::retained_source(source),
                    bray_ir::MirStorageKind::Temporary,
                    report_type,
                )?;

                bray_ir::MirPlace::new(storage, [], report_type)
            }
        };

        let cancelled = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        self.set_terminator(
            current,
            Self::retained_source(source),
            MirTerminatorKind::CheckCallOutcome {
                completed: MirEdge::new(completed, [Self::retained_operand(value)]),
                panicked: MirCallFailureEdge::new(panicked, Self::retained_place(&report)),
                cancelled: MirCallFailureEdge::new(cancelled, Self::retained_place(&report)),
                completed_report: outcome.as_ref().map(|_| Self::retained_place(&report)),
            },
        )?;

        let checked_protocol = matches!(outcome_kind, CallOutcome::Selected)
            && matches!(occurrence, bray_bound_tree::BoundExecutionSite::CallInput { .. }
                | bray_bound_tree::BoundExecutionSite::Iterate(_)
                | bray_bound_tree::BoundExecutionSite::Next(_)
                | bray_bound_tree::BoundExecutionSite::ScopedEnter(_));

        let reached = |kind| self.input.storage_flow().invocation_can_fail(occurrence, kind);
        let may_panic = !checked_protocol || reached(bray_symbols::DependencyFailureKind::Panic);

        // Protocol helpers have their own outcome, independent of the source invocation.
        let may_cancel = match outcome_kind {
            CallOutcome::Runtime => false,
            // Cancellation leaves every active scope, so it follows only a route the checker reached and planned.
            CallOutcome::Selected
                if checked_protocol
                    || matches!(occurrence, bray_bound_tree::BoundExecutionSite::Node(_)) =>
            {
                reached(bray_symbols::DependencyFailureKind::Cancellation)
            }
            CallOutcome::Selected => true,
        };

        if let Some(ty) = accepted_owner {
            for (branch, reached) in [(panicked, may_panic), (cancelled, may_cancel)] {
                if reached {
                    self.discharge_outgoing_owner(branch, source, ty)?;
                }
            }
        }

        if may_panic {
            self.finish_panic_to_active_catch(
                exit, panicked, source, MirOperand::Move(Self::retained_place(&report)), report_type,
            )?;
        } else {
            self.set_terminator(panicked, Self::retained_source(source), MirTerminatorKind::Unreachable)?;
        }

        if may_cancel {
            self.finish_cancellation(
                cancelled,
                source,
                exit,
                Some(MirOperand::Move(report)),
            )?;
        } else {
            self.set_terminator(
                cancelled,
                Self::retained_source(source),
                MirTerminatorKind::Unreachable,
            )?;
        }

        let mut result = Some(MirOperand::Value(result));

        let completed = match outcome {
            Some(outcome) => outcome.retain_completed_report(
                &mut self.builder,
                completed,
                source,
                &mut result,
            )?,
            None => completed,
        };

        Ok((
            completed,
            result.expect("completed call retains its result"),
        ))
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

        let commit = self.push_operation(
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

        Ok(commit.result().map(MirOperand::Value).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = source
            )
        }))
    }
}
