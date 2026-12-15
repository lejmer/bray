use bray_bound_tree::{AnyBoundNodeId, StorageScope};
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge, MirOperand,
    MirOperationKind, MirSourceAnchor, MirTaskTerminalState, MirTerminatorKind,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::TypeId;

use crate::lowering::LoweringError;
use crate::lowering::inputs::InputExit;
use crate::lowering::lowerer::Lowerer;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::lowering) enum CleanupDestination {
    Goto(MirBlockId),
    Return,
    PropagatePanic,
    PropagateCancellation,
}
enum CleanupEntry {
    Ordinary {
        coverage: ParameterScopeCleanup,
        exit: AnyBoundNodeId,
        /// Whether the exit completes the callable with its result.
        returning: bool,
    },
    Panic(MirOperand),
    Cancellation(MirOperand),
}

/// The storage of the parameter scope that an ordinary cleanup runs. A normal completion that
/// checks asserted postconditions cleans the body's locals, checks, and then cleans the
/// parameters. A failure while cleaning the locals still cleans the parameters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::lowering) enum ParameterScopeCleanup {
    Whole,
    Locals,
    Parameters,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::lowering) enum TerminalState {
    Completed(TypeId),
    Panicked(TypeId),
    Cancelled,
}

impl<'unit> Lowerer<'unit> {
    pub(in crate::lowering) fn finish_iteration_scope(
        &mut self,
        expression: bray_bound_tree::BoundExpressionId,
        mut lowered: crate::lowering::block::LoweredExpression,
    ) -> Result<crate::lowering::block::LoweredExpression, LoweringError> {
        let Some(current) = lowered.block else {
            return Ok(lowered);
        };

        if !self.scope_has_cleanup(StorageScope::Iteration(expression)) {
            self.end_scopes(current, &[StorageScope::Iteration(expression)]);

            return Ok(lowered);
        }

        let source = Self::retained_source(&lowered.source);

        let join = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let value = lowered
            .value
            .take()
            .map(|value| {
                let ty = self.expression_type(expression);

                let parameter = self.builder.push_block_parameter(join, Self::retained_source(&source), ty)?;

                Ok::<_, LoweringError>((value, ty, parameter))
            })
            .transpose()?;

        self.finish_exit_to_block(
            current,
            &source,
            self.active_scopes.len() - 1,
            join,
            value.as_ref().map(|(operand, ty, _)| (Self::retained_operand(operand), *ty)),
            expression.into(),
        )?;

        lowered.block = Some(join);
        lowered.value = value.map(|(_, _, parameter)| MirOperand::Value(parameter));

        Ok(lowered)
    }

    pub(in crate::lowering) fn finish_scope(
        &mut self,
        scope: StorageScope,
        current: MirBlockId,
        source: &MirSourceAnchor,
        exit: AnyBoundNodeId,
    ) -> Result<MirBlockId, LoweringError> {
        if !self.scope_has_cleanup(scope) {
            self.end_scopes(current, &[scope]);

            return Ok(current);
        }

        let continuation = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        self.finish_cleanup(
            current,
            source,
            self.active_scopes.len().saturating_sub(1),
            CleanupEntry::Ordinary {
                coverage: ParameterScopeCleanup::Whole,
                exit,
                returning: false,
            },
            CleanupDestination::Goto(continuation),
            None,
        )?;

        Ok(continuation)
    }

    pub(in crate::lowering) fn finish_exit_to_block(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        scope_depth: usize,
        target: MirBlockId,
        value: Option<(MirOperand, TypeId)>,
        exit: AnyBoundNodeId,
    ) -> Result<(), LoweringError> {
        self.finish_cleanup(
            current,
            source,
            scope_depth,
            CleanupEntry::Ordinary {
                coverage: ParameterScopeCleanup::Whole,
                exit,
                returning: false,
            },
            CleanupDestination::Goto(target),
            value,
        )
    }

    pub(in crate::lowering) fn finish_return(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        mut value: Option<(MirOperand, TypeId)>,
        exit: AnyBoundNodeId,
    ) -> Result<(), LoweringError> {
        let destination = if self.input.unit_kind().protected_frame().is_some() {
            let result_type = self.input.expression_types().callable_result_type().unwrap_or_else(|| {
                panic!("lowering cleanup contract violated: protected-frame exit {exit:?} has no callable result type")
            });

            if value.is_none() {
                value = Some((self.unit_operand(result_type), result_type));
            }

            CleanupDestination::Goto(self.terminal_state_block(source, TerminalState::Completed(result_type))?)
        } else {
            CleanupDestination::Return
        };

        self.finish_cleanup(
            current,
            source,
            0,
            CleanupEntry::Ordinary {
                coverage: ParameterScopeCleanup::Whole,
                exit,
                returning: true,
            },
            destination,
            value,
        )
    }

    /// Completes the callable normally, including by returning a propagated error. The asserted
    /// postconditions are checked after every local is cleaned up, so after `with` exits and
    /// local destructors run, and before the parameters are cleaned up.
    pub(in crate::lowering) fn finish_normal_completion(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<(MirOperand, TypeId)>,
        exit: AnyBoundNodeId,
    ) -> Result<(), LoweringError> {
        if self.input.asserted_postconditions().is_none() {
            return self.finish_return(current, source, value, exit);
        }

        let continuation = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let parameter = self.cleanup_parameter(continuation, source, value.as_ref())?;
        let ty = value.as_ref().map(|(_, ty)| *ty);

        self.finish_cleanup(
            current,
            source,
            0,
            CleanupEntry::Ordinary {
                coverage: ParameterScopeCleanup::Locals,
                exit,
                returning: true,
            },
            CleanupDestination::Goto(continuation),
            value,
        )?;

        // Only the parameters remain. The inner scopes, the pending inputs and the catches are
        // already finished, so a failed check cleans up only the parameters.
        let scopes = self.active_scopes.split_off(1);
        let catches = std::mem::take(&mut self.catch_targets);
        let inputs = std::mem::take(&mut self.input_temporaries);

        let finished = self.after_body_locals(|lowerer| {
            let value = parameter.map(MirOperand::Value).zip(ty);

            let (current, value) = lowerer.lower_postcondition_checks(continuation, source, exit, value)?;

            lowerer.finish_return(current, source, value, exit)
        });

        self.active_scopes.extend(scopes);
        self.catch_targets = catches;
        self.input_temporaries = inputs;

        finished
    }

    /// Falls through the end of the callable body. With asserted postconditions, the checks run
    /// between the cleanup of the body's locals and that of the parameters.
    pub(in crate::lowering) fn finish_body_fallthrough(
        &mut self,
        scope: StorageScope,
        current: MirBlockId,
        source: &MirSourceAnchor,
        exit: AnyBoundNodeId,
    ) -> Result<MirBlockId, LoweringError> {
        if self.input.asserted_postconditions().is_none() {
            return self.finish_scope(scope, current, source, exit);
        }

        let current = if self.scope_has_cleanup(scope) {
            let continuation = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

            self.finish_cleanup(
                current,
                source,
                0,
                CleanupEntry::Ordinary {
                    coverage: ParameterScopeCleanup::Locals,
                    exit,
                    returning: false,
                },
                CleanupDestination::Goto(continuation),
                None,
            )?;

            continuation
        } else {
            current
        };

        self.after_body_locals(|lowerer| {
            let (current, _) = lowerer.lower_postcondition_checks(current, source, exit, None)?;

            lowerer.finish_scope(scope, current, source, exit)
        })
    }

    /// Lowers what follows the cleanup of the body's locals, where the cleanup of the parameter
    /// scope covers only the parameters.
    pub(super) fn after_body_locals<T>(
        &mut self,
        lower: impl FnOnce(&mut Self) -> Result<T, LoweringError>,
    ) -> Result<T, LoweringError> {
        self.body_locals_finished = true;

        let lowered = lower(self);

        self.body_locals_finished = false;

        lowered
    }

    pub(in crate::lowering) fn finish_panic(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        report: MirOperand,
        report_type: TypeId,
        catch: Option<MirBlockId>,
        scope_depth: usize,
    ) -> Result<(), LoweringError> {
        let destination = catch.map_or(CleanupDestination::PropagatePanic, CleanupDestination::Goto);

        self.finish_cleanup(
            current,
            source,
            scope_depth,
            CleanupEntry::Panic(Self::retained_operand(&report)),
            destination,
            Some((report, report_type)),
        )
    }

    pub(in crate::lowering) fn finish_cancellation(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        report: Option<MirOperand>,
    ) -> Result<(), LoweringError> {
        let report_type = self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

        let report = report.unwrap_or(MirOperand::Immediate {
            value: bray_ir::MirImmediateValue::EmptyPanicReport,
            ty: report_type,
        });

        self.finish_cleanup(
            current,
            source,
            0,
            CleanupEntry::Cancellation(Self::retained_operand(&report)),
            CleanupDestination::PropagateCancellation,
            Some((report, report_type)),
        )
    }

    pub(super) fn terminal_state_block(
        &mut self,
        source: &MirSourceAnchor,
        terminal: TerminalState,
    ) -> Result<MirBlockId, LoweringError> {
        if let Some(block) = self.terminal_state_blocks.get(&terminal).copied() {
            return Ok(block);
        }

        let block = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let state = match terminal {
            TerminalState::Completed(result_type) => {
                let result = self
                    .builder
                    .push_block_parameter(block, Self::retained_source(source), result_type)?;

                self.publish_completion(block, source, MirOperand::Value(result))?;
                self.terminal_state_blocks.insert(terminal, block);

                return Ok(block);
            }
            TerminalState::Panicked(report_type) => {
                let report = self
                    .builder
                    .push_block_parameter(block, Self::retained_source(source), report_type)?;

                MirTaskTerminalState::Panicked(MirOperand::Value(report))
            }
            TerminalState::Cancelled => {
                let report_type = self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

                let report = self
                    .builder
                    .push_block_parameter(block, Self::retained_source(source), report_type)?;

                MirTaskTerminalState::Cancelled(MirOperand::Value(report))
            }
        };

        self.publish_terminal_state(block, source, state)?;

        self.terminal_state_blocks.insert(terminal, block);

        Ok(block)
    }

    /// Publishes the result of a protected frame, together with the report that its body leaves.
    pub(in crate::lowering) fn publish_completion(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: MirOperand,
    ) -> Result<(), LoweringError> {
        for (block, value, report) in self.completions(block, source, Some(value))? {
            let value = value.expect("a frame completes with its result");

            self.publish_terminal_state(block, source, MirTaskTerminalState::Completed { value, report })?;
        }

        Ok(())
    }

    fn publish_terminal_state(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        state: MirTaskTerminalState,
    ) -> Result<(), LoweringError> {
        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Async(MirAsyncOperation::PublishTerminalState {
                state,
                runtime: self.runtime_reference(RuntimeAbiRole::TerminalPublication),
            }),
            None,
        )?;

        self.builder.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Return { value: None, report: None },
        );

        Ok(())
    }

    /// Returns from the body, together with the report that it leaves.
    pub(in crate::lowering) fn return_completed(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<MirOperand>,
    ) -> Result<(), LoweringError> {
        for (block, value, report) in self.completions(block, source, value)? {
            self.builder.set_terminator(
                block,
                Self::retained_source(source),
                MirTerminatorKind::Return { value, report },
            );
        }

        Ok(())
    }

    fn finish_cleanup(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        scope_depth: usize,
        entry: CleanupEntry,
        destination: CleanupDestination,
        value: Option<(MirOperand, TypeId)>,
    ) -> Result<(), LoweringError> {
        let scopes = self.exit_scopes(scope_depth..self.active_scopes.len());

        let input_exit = match &entry {
            CleanupEntry::Ordinary { .. } => InputExit::Scope(scope_depth),
            CleanupEntry::Panic(_) => self.abnormal_input_exit(destination),
            CleanupEntry::Cancellation(_) => InputExit::All,
        };

        if self.input_cleanup(input_exit).is_empty() && scopes.iter().all(|scope| !self.scope_has_cleanup(*scope)) {
            if matches!(entry, CleanupEntry::Ordinary { .. }) || self.is_caught(destination) {
                self.end_scopes(current, &scopes);
            }

            match &entry {
                CleanupEntry::Ordinary { exit, .. } => {
                    return self.set_ordinary_destination(
                        current,
                        source,
                        destination,
                        value.map(|(value, _)| value),
                        scope_depth,
                        *exit,
                    );
                }
                CleanupEntry::Panic(_) | CleanupEntry::Cancellation(_) => {
                    return self.set_direct_exit(current, source, entry, destination);
                }
            }
        }

        match entry {
            CleanupEntry::Panic(report) => self.finish_abnormal_cleanup(
                super::CleanupStart::Broadcast,
                current,
                source,
                crate::cleanup_outcome::CleanupFailure::Panic(report),
                destination,
                &scopes,
                None,
            ),
            CleanupEntry::Cancellation(report) => self.finish_abnormal_cleanup(
                super::CleanupStart::Broadcast,
                current,
                source,
                crate::cleanup_outcome::CleanupFailure::Cancellation(Some(report)),
                destination,
                &scopes,
                None,
            ),
            CleanupEntry::Ordinary { coverage, exit, returning } => self.finish_ordinary_cleanup(
                current,
                source,
                destination,
                value,
                exit,
                scope_depth,
                coverage,
                returning,
            ),
        }
    }

    pub(in crate::lowering) fn cleanup_parameter(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<&(MirOperand, TypeId)>,
    ) -> Result<Option<bray_ir::MirValueId>, LoweringError> {
        value
            .map(|(_, ty)| {
                self.builder
                    .push_block_parameter(block, Self::retained_source(source), *ty)
                    .map_err(Into::into)
            })
            .transpose()
    }

    pub(in crate::lowering) fn begin_cleanup_broadcast(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, LoweringError> {
        let broadcast = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        self.builder.set_terminator(
            current,
            Self::retained_source(source),
            MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(
                MirCleanupPhase::TaskCancellation,
                MirEdge::new(broadcast, []),
            )),
        );

        Ok(broadcast)
    }

    /// Leaves with a failure where nothing needs cleanup.
    fn set_direct_exit(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        entry: CleanupEntry,
        destination: CleanupDestination,
    ) -> Result<(), LoweringError> {
        let (report, panicking) = match entry {
            CleanupEntry::Panic(report) => (report, true),
            CleanupEntry::Cancellation(report) => (report, false),
            CleanupEntry::Ordinary { .. } => unreachable!("an ordinary exit sets its destination itself"),
        };

        let report = match report {
            MirOperand::Move(place) => place,
            report => {
                let ty = self.builder.operand_type(&report);

                self.materialize_synthetic_place(current, Self::retained_source(source), report, ty)?
            }
        };

        let current = self.join_pending_failure(current, source, &report, destination, panicking)?;

        let cancellation = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        let lifecycle = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let [cancellation_report, lifecycle_report] = [cancellation, lifecycle].map(|block| {
            self.builder
                .push_block_parameter(block, Self::retained_source(source), report.ty())
        });

        self.builder.set_terminator(
            cancellation,
            Self::retained_source(source),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, [MirOperand::Value(cancellation_report?)]),
            )),
        );

        self.set_destination(lifecycle, source, destination, Some(MirOperand::Value(lifecycle_report?)))?;

        let edge = MirCleanupEdge::new(
            MirCleanupPhase::TaskCancellation,
            MirEdge::new(cancellation, [MirOperand::Move(Self::retained_place(&report))]),
        );

        let terminator = if panicking {
            MirTerminatorKind::Panic { report: MirOperand::Move(report), cleanup: edge }
        } else {
            MirTerminatorKind::CancelCurrentRun { cleanup: edge }
        };

        self.builder.set_terminator(current, Self::retained_source(source), terminator);

        Ok(())
    }

    pub(in crate::lowering) fn set_destination(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        destination: CleanupDestination,
        value: Option<MirOperand>,
    ) -> Result<(), LoweringError> {
        let destination = if self.input.unit_kind().protected_frame().is_some()
            && self.builder.block_kind(block) != MirBlockKind::CleanupBroadcast
        {
            match destination {
                CleanupDestination::PropagatePanic => {
                    let report = self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

                    CleanupDestination::Goto(self.terminal_state_block(source, TerminalState::Panicked(report))?)
                }
                CleanupDestination::PropagateCancellation => {
                    CleanupDestination::Goto(self.terminal_state_block(source, TerminalState::Cancelled)?)
                }
                CleanupDestination::Goto(_) | CleanupDestination::Return => destination,
            }
        } else {
            destination
        };

        let terminator = match destination {
            CleanupDestination::Goto(target) => {
                MirTerminatorKind::Goto(MirEdge::new(target, value))
            }
            CleanupDestination::Return => return self.return_completed(block, source, value),
            CleanupDestination::PropagatePanic => MirTerminatorKind::PropagatePanic {
                report: value.unwrap_or_else(|| {
                    panic!(
                        "lowering cleanup contract violated: panic propagation from block {block:?} requires a report operand"
                    )
                }),
                runtime: self.runtime_reference(RuntimeAbiRole::PanicPropagation),
            },
            CleanupDestination::PropagateCancellation => MirTerminatorKind::PropagateCancellation {
                report: value.expect("cancelled cleanup must retain its report"),
                runtime: self.runtime_reference(RuntimeAbiRole::PanicPropagation),
            },
        };

        self.builder.set_terminator(block, Self::retained_source(source), terminator);

        Ok(())
    }
}
