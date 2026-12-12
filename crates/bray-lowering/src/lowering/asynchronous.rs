use bray_bound_tree::{
    AsyncSuspensionKind, AsyncTaskOperationKind, BoundAwaitExpression, BoundCallResult, BoundDependencySubject,
    BoundExpressionId,
};
use bray_compiler_known::ImplementationHook;
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirBlockKind, MirCall, MirCallArgument, MirEdge, MirFrameInitializer,
    MirFrameReference, MirFrameState, MirFrameStateId, MirOperand, MirOperationKind, MirRuntimeReference,
    MirSourceAnchor, MirTerminatorKind,
};
use bray_runtime_interface::{ExecutionLaneRequirement, RuntimeAbiRole};

use super::LoweringError;
use super::block::LoweredExpression;
use super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(super) fn lower_await(
        &mut self,
        id: BoundExpressionId,
        expression: BoundAwaitExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let lowered = self.lower_expression(expression.operand(), current)?;

        let Some(current) = lowered.block else {
            return Ok(lowered);
        };

        let Some(frame) = lowered.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = expression.operand()
            );
        };

        let source = self.source(expression.origin());

        if !self
            .input
            .storage_flow()
            .suspension(id)
            .expect("await retains its checked reachability")
            .is_reachable()
        {
            self.builder
                .set_terminator(current, Self::retained_source(&source), MirTerminatorKind::Unreachable);

            return Ok(LoweredExpression::terminated(source));
        }

        let suspension = self.input.suspension(id).expect("checked await retains its suspension");

        assert_eq!(
            suspension.kind(),
            AsyncSuspensionKind::Await { operand: expression.operand() },
            "checked await retains its exact operand"
        );

        let completion = self.expression_type(id);

        let awaited = self.lower_awaited_frame(frame, Some(completion), current, Self::retained_source(&source))?;

        let (block, value) = self.finish_typed_call_panic_check(
            id,
            awaited.block.expect("await resumes to its completion"),
            &source,
            &awaited.value.expect("await publishes its completion value"),
            completion,
            None,
            crate::lowering::expression::CallOutcome::Selected,
        )?;

        // Take the child's outcome before observing a new cancellation request.
        // Publish the completed value in its checked output slot before the new
        // cancellation edge, so that a cancellation from here on ends the value.
        let completed = self.materialize_temporary(
            id,
            LoweredExpression::continuing(block, Some(value), Self::retained_source(&source)),
        )?;

        let value = completed.value.expect("await completion retains its produced value");

        let (resume, value) = self.continue_committed_frame(block, &source, Some(value))?;

        Ok(LoweredExpression::continuing(resume, value, source))
    }

    pub(super) fn continue_committed_frame(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        mut value: Option<MirOperand>,
    ) -> Result<(MirBlockId, Option<MirOperand>), LoweringError> {
        let retention = self.frame_retention(source)?;
        let cancellation = self.suspension_cleanup_edge(source, retention)?;

        let resume = self
            .builder
            .push_block(Self::retained_source(source), self.builder.block_kind(block))?;

        let continuation = crate::continuation::forward_cleanup_result(&mut self.builder, source, resume, &mut value)?;

        self.branch_frame_cancellation(block, source, continuation, cancellation)?;

        Ok((resume, value))
    }

    /// Awaits a child frame. A cancellation of this frame that arrives meanwhile leaves every active scope.
    pub(super) fn lower_awaited_frame(
        &mut self,
        frame_value: MirOperand,
        completion: Option<bray_symbols::TypeId>,
        current: MirBlockId,
        source: MirSourceAnchor,
    ) -> Result<LoweredExpression, LoweringError> {
        let retention = self.frame_retention(&source)?;
        let cancellation = self.suspension_cleanup_edge(&source, retention.clone())?;

        self.drive_frame(frame_value, completion, current, source, retention, cancellation)
    }

    /// Awaits a child frame inside a cleanup, whose shield holds back a cancellation of this frame until the cleanup ends.
    pub(super) fn lower_shielded_frame(
        &mut self,
        frame_value: MirOperand,
        completion: Option<bray_symbols::TypeId>,
        current: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<LoweredExpression, LoweringError> {
        let retention = self.frame_retention(source)?;

        let unreachable = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::CleanupBroadcast)?;

        self.builder
            .set_terminator(unreachable, Self::retained_source(source), MirTerminatorKind::Unreachable);

        let cancellation =
            bray_ir::MirCleanupEdge::new(bray_ir::MirCleanupPhase::TaskCancellation, MirEdge::new(unreachable, []));

        self.drive_frame(
            frame_value,
            completion,
            current,
            Self::retained_source(source),
            retention,
            cancellation,
        )
    }

    fn drive_frame(
        &mut self,
        frame_value: MirOperand,
        completion: Option<bray_symbols::TypeId>,
        current: MirBlockId,
        source: MirSourceAnchor,
        retention: bray_ir::MirFrameRetention,
        cancellation: bray_ir::MirCleanupEdge,
    ) -> Result<LoweredExpression, LoweringError> {
        let Some(parent) = self.input.unit_kind().protected_frame() else {
            panic!("lowering contract violation: AwaitOutsideProtectedFrame {source:?}");
        };

        let resume = self
            .builder
            .push_block(Self::retained_source(&source), self.builder.block_kind(current))?;

        let state = MirFrameState::new(self.next_frame_state()?, resume, retention);

        let value = crate::continuation::await_frame(
            &mut self.builder,
            current,
            &source,
            parent,
            frame_value,
            completion,
            &state,
            cancellation,
        )?;

        self.frame_states.push(state);

        Ok(LoweredExpression::continuing(resume, value.map(MirOperand::Value), source))
    }

    pub(in crate::lowering) fn branch_frame_cancellation(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        resume: MirEdge,
        cancellation: bray_ir::MirCleanupEdge,
    ) -> Result<(), LoweringError> {
        let cancelled = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        self.builder.set_terminator(
            cancelled,
            Self::retained_source(source),
            MirTerminatorKind::CancelCurrentRun { cleanup: cancellation },
        );

        let boolean = self.representation_type(bray_compiler_known::RepresentationRole::ScalarBool)?;

        let requested = self
            .builder
            .push_operation(
                current,
                Self::retained_source(source),
                MirOperationKind::Async(MirAsyncOperation::ObserveFrameCancellation),
                Some(boolean),
            )?
            .result()
            .expect("frame cancellation observation returns a boolean");

        self.builder.set_terminator(
            current,
            Self::retained_source(source),
            MirTerminatorKind::Branch {
                condition: MirOperand::Value(requested),
                then_edge: MirEdge::new(cancelled, []),
                else_edge: resume,
            },
        );

        Ok(())
    }

    pub(super) fn lower_call_operation(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: MirSourceAnchor,
        call: MirCall,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let task_operation = self.input.task_operation(expression);

        let operation = match task_operation {
            Some(AsyncTaskOperationKind::Start) => {
                let frame = call_receiver(&call, expression);

                MirOperationKind::Async(MirAsyncOperation::StartTask {
                    frame: MirFrameReference::Erased,
                    value: frame,
                    allocation: self.runtime_reference(RuntimeAbiRole::TaskAllocation),
                    start: self.runtime_reference(RuntimeAbiRole::TaskStart),
                })
            }
            Some(kind @ (AsyncTaskOperationKind::Join | AsyncTaskOperationKind::Cancel)) => {
                let task = call_receiver(&call, expression);
                let variants = self.run_result_representation();

                let BoundCallResult::LazyFuture(result) = call.result() else {
                    panic!(
                        "lowering contract violation: InvalidTaskOperation {value:?}",
                        value = expression
                    );
                };

                MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                    frame: MirFrameReference::Erased,
                    initializer: MirFrameInitializer::TaskObservation {
                        task,
                        result,
                        variants: bray_ir::MirRunResultVariants::new(
                            variants.completed_variant,
                            variants.panicked_variant,
                            variants.cancelled_variant,
                        ),
                        runtime: self.runtime_reference(RuntimeAbiRole::TaskObservationCreation),
                        request_cancellation: kind == AsyncTaskOperationKind::Cancel,
                    },
                })
            }
            None => match call.result() {
                BoundCallResult::Immediate(_) => MirOperationKind::Call(call),
                BoundCallResult::LazyFuture(_) => MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                    frame: MirFrameReference::Erased,
                    initializer: MirFrameInitializer::Callable(call),
                }),
            },
        };

        let result_type = self.expression_type(expression);

        let admission = match &operation {
            MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => match call.target() {
                bray_ir::MirCallTarget::Direct(_) => Some(bray_ir::MirOutgoingOwner::Invocation {
                    selection: call.callable_selection().expect("direct factory retains its checked selection"),
                    result: call.result(),
                }),
                bray_ir::MirCallTarget::Indirect { callee, .. } => {
                    Some(bray_ir::MirOutgoingOwner::FrameFactory(callee.clone()))
                }
                target => {
                    panic!("checked asynchronous construction retains a direct or indirect factory, got {target:?}")
                }
            },
            _ => None,
        };

        let block = match &admission {
            // Admission and discharge refer to the same evaluated factory or selected declaration.
            Some(owner) => self.admit_outgoing(expression, block, &source, owner.clone())?,
            None => block,
        };

        let (block, value) = self.push_checked_value_operation(
            expression,
            block,
            Self::retained_source(&source),
            operation,
            result_type,
        )?;

        if let Some(owner) = admission {
            self.discharge_outgoing(block, &source, owner)?;
        }

        Ok((block, value))
    }

    pub(super) fn runtime_reference(&self, role: RuntimeAbiRole) -> MirRuntimeReference {
        MirRuntimeReference::new(role, self.input.target().runtime_abi())
    }

    pub(super) fn execution_lane_requirements(&self) -> Vec<ExecutionLaneRequirement> {
        if self.completion_cleanup.is_some() {
            // Concrete lifecycle realization supplies requirements after substitution.
            return Vec::new();
        }

        let requirements = self.input.body_behavior().execution_requirements();

        lower_execution_requirements(self.input.available_compiler_known_symbols(), requirements.iter().copied())
    }

    pub(super) fn next_frame_state(&self) -> Result<MirFrameStateId, LoweringError> {
        // State zero describes initial captures and is assembled after body lowering.
        let state = self
            .frame_states
            .len()
            .checked_add(1)
            .and_then(|state| u32::try_from(state).ok())
            .ok_or(LoweringError::MirCapacity(bray_ir::MirCapacityError::IdentityCapacityExceeded))?;

        Ok(MirFrameStateId::new(state))
    }

    pub(super) fn frame_affinity(&self) -> bray_runtime_interface::ProtectedFrameAffinity {
        frame_affinity(self.input.frame_dependencies())
    }
}
fn frame_affinity(dependencies: &[BoundDependencySubject]) -> bray_runtime_interface::ProtectedFrameAffinity {
    if dependencies
        .iter()
        .any(|subject| matches!(subject, BoundDependencySubject::ExactThreadStatic(_)))
    {
        bray_runtime_interface::ProtectedFrameAffinity::OriginThread
    } else {
        bray_runtime_interface::ProtectedFrameAffinity::Movable
    }
}

fn call_receiver(call: &MirCall, expression: BoundExpressionId) -> MirOperand {
    call.arguments()
        .iter()
        .find_map(|argument| match argument {
            MirCallArgument::Receiver { value, .. } => {
                // The async operation owns the same immutable operand independently of the call.
                Some(value.clone())
            }
            MirCallArgument::Explicit { .. } => None,
        })
        .unwrap_or_else(|| {
            panic!(
                "lowering contract violation: InvalidTaskOperation {value:?}",
                value = expression
            )
        })
}

/// Lowers established execution predicates to native lane requirements.
pub fn lower_execution_requirements(
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    requirements: impl IntoIterator<Item = bray_symbols::CallableExecutionRequirement>,
) -> Vec<ExecutionLaneRequirement> {
    requirements
        .into_iter()
        .map(|requirement| match known.symbol_implementation(requirement.declaration()) {
            Some(ImplementationHook::BlockingExecution) => ExecutionLaneRequirement::Blocking,
            Some(ImplementationHook::ComputeExecution) => ExecutionLaneRequirement::Compute,
            Some(ImplementationHook::MainThreadExecution) => ExecutionLaneRequirement::MainThread,
            hook => panic!("checked execution requirement has no lane: {hook:?}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{BoundDependencySubject, BoundUnitId, BoundUnitKind, CheckedAsync};
    use bray_runtime_interface::ProtectedFrameAffinity;
    use bray_symbols::{StaticSymbolId, SymbolId};

    use super::frame_affinity;

    #[test]
    fn exact_thread_static_dependencies_pin_the_protected_frame() {
        let unit = BoundUnitId::new(91);
        let root = StaticSymbolId::from_symbol_id(SymbolId::new(7));

        let pinned = CheckedAsync::try_new(
            unit,
            BoundUnitKind::CallableBody,
            [BoundDependencySubject::ExactThreadStatic(root)],
            [],
            [],
            [],
            [],
            false,
        )
        .unwrap_or_else(|error| panic!("pinned async analysis must validate: {error:?}"));

        let movable = CheckedAsync::try_new(unit, BoundUnitKind::CallableBody, [], [], [], [], [], false)
            .unwrap_or_else(|error| panic!("movable async analysis must validate: {error:?}"));

        assert_eq!(
            frame_affinity(pinned.frame_dependencies()),
            ProtectedFrameAffinity::OriginThread
        );

        assert_eq!(frame_affinity(movable.frame_dependencies()), ProtectedFrameAffinity::Movable);
    }
}
