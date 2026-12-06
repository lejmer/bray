use bray_bound_tree::{AnyBoundNodeId, StorageScope};
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge,
    MirOperand, MirOperationKind, MirSourceAnchor, MirTaskTerminalState, MirTerminatorKind,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::TypeId;

use crate::input::ScopeExitCleanupStatus;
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
    Ordinary(ParameterScopeCleanup),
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

        if !matches!(
            self.scope_cleanup_status(StorageScope::Iteration(expression), expression.into()),
            ScopeExitCleanupStatus::Cleanup
        ) {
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

                let parameter =
                    self.builder
                        .push_block_parameter(join, Self::retained_source(&source), ty)?;

                Ok::<_, LoweringError>((value, ty, parameter))
            })
            .transpose()?;

        self.finish_exit_to_block(
            current,
            &source,
            self.active_scopes.len() - 1,
            join,
            value
                .as_ref()
                .map(|(operand, ty, _)| (Self::retained_operand(operand), *ty)),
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
        if !matches!(
            self.scope_cleanup_status(scope, exit),
            ScopeExitCleanupStatus::Cleanup
        ) {
            return Ok(current);
        }

        let continuation = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        self.finish_cleanup(
            current,
            source,
            self.active_scopes.len().saturating_sub(1),
            CleanupEntry::Ordinary(ParameterScopeCleanup::Whole),
            CleanupDestination::Goto(continuation),
            None,
            exit,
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
            CleanupEntry::Ordinary(ParameterScopeCleanup::Whole),
            CleanupDestination::Goto(target),
            value,
            exit,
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
            let result_type = self
                .input
                .expression_types()
                .callable_result_type()
                .unwrap_or_else(|| {
                    panic!(
                        "lowering cleanup contract violated: protected-frame exit {exit:?} has no callable result type"
                    )
                });

            if value.is_none() {
                value = Some((self.unit_operand(result_type), result_type));
            }

            CleanupDestination::Goto(
                self.terminal_state_block(source, TerminalState::Completed(result_type))?,
            )
        } else {
            CleanupDestination::Return
        };

        self.finish_cleanup(
            current,
            source,
            0,
            CleanupEntry::Ordinary(ParameterScopeCleanup::Whole),
            destination,
            value,
            exit,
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

        let continuation = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let parameter = self.cleanup_parameter(continuation, source, value.as_ref())?;
        let ty = value.as_ref().map(|(_, ty)| *ty);

        self.finish_cleanup(
            current,
            source,
            0,
            CleanupEntry::Ordinary(ParameterScopeCleanup::Locals),
            CleanupDestination::Goto(continuation),
            value,
            exit,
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

        let current = if self.scope_cleanup_status(scope, exit) == ScopeExitCleanupStatus::Cleanup {
            let continuation = self
                .builder
                .push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

            self.finish_cleanup(
                current,
                source,
                0,
                CleanupEntry::Ordinary(ParameterScopeCleanup::Locals),
                CleanupDestination::Goto(continuation),
                None,
                exit,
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

    #[expect(
        clippy::too_many_arguments,
        reason = "panic cleanup requires the complete transfer and cleanup context"
    )]
    pub(in crate::lowering) fn finish_panic(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        report: MirOperand,
        report_type: TypeId,
        catch: Option<MirBlockId>,
        scope_depth: usize,
        exit: AnyBoundNodeId,
    ) -> Result<(), LoweringError> {
        let destination =
            catch.map_or(CleanupDestination::PropagatePanic, CleanupDestination::Goto);

        self.finish_cleanup(
            current,
            source,
            scope_depth,
            CleanupEntry::Panic(Self::retained_operand(&report)),
            destination,
            Some((report, report_type)),
            exit,
        )
    }

    pub(in crate::lowering) fn finish_cancellation(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        exit: AnyBoundNodeId,
        report: Option<MirOperand>,
    ) -> Result<(), LoweringError> {
        let report_type =
            self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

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
            exit,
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

        let block = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let state = match terminal {
            TerminalState::Completed(result_type) => {
                let result = self.builder.push_block_parameter(
                    block,
                    Self::retained_source(source),
                    result_type,
                )?;

                MirTaskTerminalState::Completed {
                    value: MirOperand::Value(result),
                    report: self.pending_report(),
                }
            }
            TerminalState::Panicked(report_type) => {
                let report = self.builder.push_block_parameter(
                    block,
                    Self::retained_source(source),
                    report_type,
                )?;

                MirTaskTerminalState::Panicked(MirOperand::Value(report))
            }
            TerminalState::Cancelled => {
                let report_type =
                    self.representation_type(bray_compiler_known::RepresentationRole::PanicReport)?;

                let report = self.builder.push_block_parameter(
                    block,
                    Self::retained_source(source),
                    report_type,
                )?;

                MirTaskTerminalState::Cancelled(MirOperand::Value(report))
            }
        };

        self.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Async(MirAsyncOperation::PublishTerminalState {
                state,
                runtime: self.runtime_reference(RuntimeAbiRole::TerminalPublication),
            }),
            None,
        )?;

        self.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Return {
                value: None,
                report: None,
            },
        )?;

        self.terminal_state_blocks.insert(terminal, block);

        Ok(block)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "cleanup finalization requires the complete transfer and cleanup context"
    )]
    fn finish_cleanup(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        scope_depth: usize,
        entry: CleanupEntry,
        destination: CleanupDestination,
        value: Option<(MirOperand, TypeId)>,
        exit: AnyBoundNodeId,
    ) -> Result<(), LoweringError> {
        if scope_depth < self.active_scopes.len()
            && self.active_scopes.last().is_some_and(|scope| {
                self.scope_cleanup_status(*scope, exit) == ScopeExitCleanupStatus::Unreachable
            })
        {
            // Constant propagation can leave a syntactic branch with no checked exit.
            // Consume that reachability result before requesting its cleanup plan.
            self.set_terminator(
                current,
                Self::retained_source(source),
                MirTerminatorKind::Unreachable,
            )?;

            return Ok(());
        }

        let plans = self.cleanup_plans(scope_depth, exit);

        let input_exit = match &entry {
            CleanupEntry::Ordinary(_) => InputExit::Scope(scope_depth),
            CleanupEntry::Panic(_) => self.abnormal_input_exit(destination),
            CleanupEntry::Cancellation(_) => InputExit::All,
        };

        if self.input_cleanup(input_exit).is_empty() && plans.iter().all(|plan| !plan.has_cleanup())
        {
            match &entry {
                CleanupEntry::Ordinary(_) => {
                    return self.set_ordinary_destination(
                        current,
                        source,
                        destination,
                        value.map(|(value, _)| value),
                        scope_depth,
                        exit,
                    );
                }
                CleanupEntry::Panic(_) | CleanupEntry::Cancellation(_)
                    if !self.has_pending_failure_reports(
                        destination,
                        matches!(entry, CleanupEntry::Panic(_)),
                    ) =>
                {
                    return self.set_direct_exit(current, source, entry, destination, value);
                }
                CleanupEntry::Panic(_) | CleanupEntry::Cancellation(_) => {}
            }
        }

        match entry {
            CleanupEntry::Panic(report) => {
                self.finish_abnormal_cleanup(
                    super::CleanupStart::Broadcast,
                    current,
                    source,
                    crate::cleanup_outcome::CleanupFailure::Panic(report),
                    destination,
                    &plans,
                    None,
                )
            }
            CleanupEntry::Cancellation(report) => {
                self.finish_abnormal_cleanup(
                    super::CleanupStart::Broadcast,
                    current,
                    source,
                    crate::cleanup_outcome::CleanupFailure::Cancellation(Some(report)),
                    destination,
                    &plans,
                    None,
                )
            }
            CleanupEntry::Ordinary(coverage) => self.finish_ordinary_cleanup(
                current,
                source,
                destination,
                value,
                exit,
                &plans,
                input_exit,
                coverage,
            ),
        }
    }

    pub(super) fn cleanup_plans(
        &self,
        scope_depth: usize,
        exit: AnyBoundNodeId,
    ) -> Vec<&'unit bray_bound_tree::StorageExitDecision> {
        self.input
            .cleanup_plans(&self.active_scopes, scope_depth, exit)
    }

    fn scope_cleanup_status(
        &self,
        scope: StorageScope,
        exit: AnyBoundNodeId,
    ) -> ScopeExitCleanupStatus {
        self.input.scope_cleanup_status(scope, exit)
    }

    pub(in crate::lowering) fn push_cleanup_access(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        access: bray_bound_tree::StorageAccessId,
        completed: bool,
        value: Option<(bray_ir::MirValueId, TypeId)>,
    ) -> Result<(MirBlockId, Option<(bray_ir::MirValueId, TypeId)>), LoweringError> {
        let place = self.place_for_access(access, false)?;

        self.push_cleanup_place(block, source, phase, access, place, completed, value)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "cleanup construction requires the resolved place and its checked context"
    )]
    pub(in crate::lowering) fn push_cleanup_place(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        access: bray_bound_tree::StorageAccessId,
        place: bray_ir::MirPlace,
        completed: bool,
        value: Option<(bray_ir::MirValueId, TypeId)>,
    ) -> Result<(MirBlockId, Option<(bray_ir::MirValueId, TypeId)>), LoweringError> {
        if phase == MirCleanupPhase::LifecycleResolution
            && self.receiver_cleanup.as_ref().is_some_and(|receiver| {
                receiver.mode.is_none()
                    && self.storages.get(&receiver.identity) == Some(&place.storage())
            })
        {
            assert!(
                value.is_none(),
                "implicit receiver cleanup has no pending expression result"
            );

            return self
                .defer_receiver_cleanup(block, source, access, place, completed)
                .map(|block| (block, None));
        }

        let cleanup_source = self.cleanup_source(access);
        let state = self.initialization_guards.get(&place.storage());
        let guard = state.map(|state| Self::retained_place(&state.guard));

        let parts = state
            .map(|state| std::sync::Arc::clone(&state.parts))
            .unwrap_or_default();

        if parts.is_empty() {
            return self.push_guarded_cleanup(
                block,
                &cleanup_source,
                phase,
                place,
                guard,
                None,
                completed,
                value,
            );
        }

        self.guarded_cleanup_region(
            block,
            source,
            place,
            guard,
            value,
            |lowerer, block, place, value| {
                lowerer.push_part_cleanup(
                    block,
                    &cleanup_source,
                    phase,
                    crate::lowering::arrays::CleanupPartCursor::new(access, place, parts, 0),
                    value,
                    None,
                )
            },
        )
    }

    pub(super) fn cleanup_source(
        &self,
        access: bray_bound_tree::StorageAccessId,
    ) -> MirSourceAnchor {
        let source = self
            .input
            .storage_plan()
            .access(access)
            .unwrap_or_else(|| {
                panic!("lowering cleanup contract violated: missing storage access {access:?}")
            })
            .source();

        self.source(bray_bound_tree::BoundNodeOrigin::source(source))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "guarded cleanup retains the independent guard, release protocol, completion state, and result"
    )]
    pub(in crate::lowering) fn push_guarded_cleanup(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        place: bray_ir::MirPlace,
        guard: Option<bray_ir::MirPlace>,
        release: Option<bray_bound_tree::StorageProtocolCall>,
        completed: bool,
        value: Option<(bray_ir::MirValueId, TypeId)>,
    ) -> Result<(MirBlockId, Option<(bray_ir::MirValueId, TypeId)>), LoweringError> {
        self.guarded_cleanup_region(
            block,
            source,
            place,
            guard,
            value,
            |lowerer, block, place, value| {
                let owner = place.ty();

                let block =
                    lowerer.push_cleanup_action(block, source, phase, place, release, completed)?;

                if release.is_some() {
                    lowerer.discharge_outgoing_owner(block, source, owner)?;
                }

                Ok((block, value))
            },
        )
    }

    pub(in crate::lowering) fn guarded_cleanup_region(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: bray_ir::MirPlace,
        guard: Option<bray_ir::MirPlace>,
        value: Option<(bray_ir::MirValueId, TypeId)>,
        body: impl FnOnce(
            &mut Self,
            MirBlockId,
            bray_ir::MirPlace,
            Option<(bray_ir::MirValueId, TypeId)>,
        )
            -> Result<(MirBlockId, Option<(bray_ir::MirValueId, TypeId)>), LoweringError>,
    ) -> Result<(MirBlockId, Option<(bray_ir::MirValueId, TypeId)>), LoweringError> {
        if let Some(guard) = guard {
            let kind = self.builder.block_kind(block);

            let perform = self
                .builder
                .push_block(Self::retained_source(source), kind)?;

            let continuation = self
                .builder
                .push_block(Self::retained_source(source), kind)?;

            let forwarded = value.map(|(value, ty)| (MirOperand::Value(value), ty));
            let perform_value = self.cleanup_parameter(perform, source, forwarded.as_ref())?;

            let continuation_value =
                self.cleanup_parameter(continuation, source, forwarded.as_ref())?;

            self.set_terminator(
                block,
                Self::retained_source(source),
                MirTerminatorKind::Branch {
                    condition: MirOperand::Copy(guard),
                    then_edge: MirEdge::new(
                        perform,
                        value.map(|(value, _)| MirOperand::Value(value)),
                    ),
                    else_edge: MirEdge::new(
                        continuation,
                        value.map(|(value, _)| MirOperand::Value(value)),
                    ),
                },
            )?;

            let (perform, perform_value) = self.guard_cleanup_payloads(
                perform,
                continuation,
                source,
                &place,
                perform_value.zip(value.map(|(_, ty)| ty)),
            )?;

            let (perform, perform_value) = body(self, perform, place, perform_value)?;

            self.set_terminator(
                perform,
                Self::retained_source(source),
                MirTerminatorKind::Goto(MirEdge::new(
                    continuation,
                    perform_value.map(|(value, _)| MirOperand::Value(value)),
                )),
            )?;

            return Ok((
                continuation,
                continuation_value.zip(value.map(|(_, ty)| ty)),
            ));
        }

        body(self, block, place, value)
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
        let broadcast = self.builder.push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        self.set_terminator(
            current,
            Self::retained_source(source),
            MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(
                MirCleanupPhase::TaskCancellation,
                MirEdge::new(broadcast, []),
            )),
        )?;

        Ok(broadcast)
    }

    fn set_direct_exit(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        entry: CleanupEntry,
        destination: CleanupDestination,
        value: Option<(MirOperand, TypeId)>,
    ) -> Result<(), LoweringError> {
        match entry {
            CleanupEntry::Ordinary(_) => {
                self.set_destination(current, source, destination, value.map(|(value, _)| value))
            }
            entry @ (CleanupEntry::Panic(_) | CleanupEntry::Cancellation(_)) => {
                let cancellation = self.builder.push_block(
                    Self::retained_source(source),
                    MirBlockKind::CleanupBroadcast,
                )?;

                let lifecycle = self.builder.push_block(
                    Self::retained_source(source),
                    MirBlockKind::LifecycleResolution,
                )?;

                let cancellation_value =
                    self.cleanup_parameter(cancellation, source, value.as_ref())?;

                let lifecycle_value = self.cleanup_parameter(lifecycle, source, value.as_ref())?;

                self.set_terminator(
                    cancellation,
                    Self::retained_source(source),
                    MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                        MirCleanupPhase::LifecycleResolution,
                        MirEdge::new(lifecycle, cancellation_value.map(MirOperand::Value)),
                    )),
                )?;

                self.set_destination(
                    lifecycle,
                    source,
                    destination,
                    lifecycle_value.map(MirOperand::Value),
                )?;

                let edge = MirCleanupEdge::new(
                    MirCleanupPhase::TaskCancellation,
                    MirEdge::new(cancellation, value.map(|(value, _)| value)),
                );

                let terminator = match entry {
                    CleanupEntry::Panic(report) => MirTerminatorKind::Panic {
                        report,
                        cleanup: edge,
                    },
                    CleanupEntry::Cancellation(_) => {
                        MirTerminatorKind::CancelCurrentRun { cleanup: edge }
                    }
                    CleanupEntry::Ordinary(_) => unreachable!(),
                };

                self.set_terminator(current, Self::retained_source(source), terminator)?;

                Ok(())
            }
        }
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
                    let report = self.representation_type(
                        bray_compiler_known::RepresentationRole::PanicReport,
                    )?;

                    CleanupDestination::Goto(
                        self.terminal_state_block(source, TerminalState::Panicked(report))?,
                    )
                }
                CleanupDestination::PropagateCancellation => CleanupDestination::Goto(
                    self.terminal_state_block(source, TerminalState::Cancelled)?,
                ),
                CleanupDestination::Goto(_) | CleanupDestination::Return => destination,
            }
        } else {
            destination
        };

        let terminator = match destination {
            CleanupDestination::Goto(target) => {
                MirTerminatorKind::Goto(MirEdge::new(target, value))
            }
            CleanupDestination::Return => MirTerminatorKind::Return { value, report: self.pending_report() },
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

        self.set_terminator(block, Self::retained_source(source), terminator)?;

        Ok(())
    }
}
