use bray_bound_tree::LifecycleCallable;
use bray_ir::{
    MirBlockId, MirCallableReference, MirCleanupPhase, MirEdge, MirOperand, MirOperationKind,
    MirPlace, MirSourceAnchor,
};

use crate::cleanup_outcome::CleanupOutcome;
use crate::lowering::LoweringError;
use crate::lowering::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(super) fn push_cleanup_action(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        place: MirPlace,
        release: Option<bray_bound_tree::StorageProtocolCall>,
        completed: bool,
    ) -> Result<MirBlockId, LoweringError> {
        if let Some(abandoned) = self
            .receiver_cleanup
            .as_ref()
            .and_then(|receiver| receiver.mode)
            && phase == MirCleanupPhase::LifecycleResolution
            && release.is_none()
            // An ordinary tail resolves an inactive future as structural disposal does.
            // Abandonment destroys the future that quiescence already retained.
            && (abandoned
                || self.type_representation(place.ty())
                    != Some(bray_compiler_known::RepresentationRole::Future))
        {
            let operation =
                if abandoned || completed || self.input.type_finalizer_is_complete(place.ty()) {
                    MirOperationKind::Destroy {
                        collection: None,
                        place,
                        abandoned: Some(MirOperand::Immediate {
                            value: bray_ir::MirImmediateValue::Boolean(abandoned),
                            ty: self.representation_type(
                                bray_compiler_known::RepresentationRole::ScalarBool,
                            )?,
                        }),
                    }
                } else {
                    MirOperationKind::Cleanup {
                        phase,
                        place,
                        collection: None,
                    }
                };

            return self.resolve_structural_cleanup(block, source, operation);
        }

        self.push_ordinary_cleanup_action(block, source, phase, place, release, completed)
    }

    fn push_ordinary_cleanup_action(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        phase: MirCleanupPhase,
        place: MirPlace,
        release: Option<bray_bound_tree::StorageProtocolCall>,
        completed: bool,
    ) -> Result<MirBlockId, LoweringError> {
        let owner = place.ty();
        let completed = completed || self.input.type_finalizer_is_complete(owner);

        if release.is_none()
            && phase == MirCleanupPhase::LifecycleResolution
            && self.type_representation(owner)
                == Some(bray_compiler_known::RepresentationRole::Future)
        {
            return if self.cleanup_suspension().is_some() {
                self.push_inactive_cleanup(block, source, place)
            } else {
                // Checking admits the selected captures at this synchronous boundary,
                // including deferred generic instances. Preserve that choice in imported MIR.
                self.resolve_structural_cleanup(
                    block,
                    source,
                    MirOperationKind::Async(bray_ir::MirAsyncOperation::ResolveInactiveFrame {
                        frame: MirOperand::Move(place),
                        runtime: self.runtime_reference(
                            bray_runtime_interface::RuntimeAbiRole::InactiveFrameResolution,
                        ),
                    }),
                )
            };
        }

        if release.is_none()
            && !completed
            && phase == MirCleanupPhase::LifecycleResolution
            && let Some(callable) = self.input.cleanup_type(owner).and_then(|ty| ty.finalizer())
            && (callable.result.execution() == bray_symbols::CallableExecution::Synchronous
                || self.input.unit_kind().protected_frame().is_some()
                || self.input.semantic_values().type_is_concrete(owner))
        {
            return self.push_finalizer(block, source, place, callable);
        }

        if let Some(release) = release {
            self.set_storage_initialized(block, source, &place, false)?;
            self.push_storage_protocol_call(block, source, &place, release, true)?;

            return if let Some(outcome) = &self.cleanup_outcome {
                Ok(outcome.check(&mut self.builder, block, source, false)?)
            } else {
                Ok(self
                    .check_ordinary_cleanup(block, source, Some(owner), false, None, None)?
                    .0)
            };
        }

        self.resolve_structural_cleanup(
            block,
            source,
            if completed && phase == MirCleanupPhase::LifecycleResolution {
                MirOperationKind::Destroy {
                    collection: None,
                    place,
                    abandoned: None,
                }
            } else {
                MirOperationKind::Cleanup {
                    phase,
                    place,
                    collection: None,
                }
            },
        )
    }

    fn resolve_structural_cleanup(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        operation: MirOperationKind,
    ) -> Result<MirBlockId, LoweringError> {
        let local = self.cleanup_outcome.is_none();

        let outcome = match &self.cleanup_outcome {
            // Structural traversal borrows the existing collection's immutable storage identities.
            Some(outcome) => outcome.clone(),
            None => self.create_cleanup_outcome(block, source)?,
        };

        let retention = if matches!(
            operation,
            MirOperationKind::Cleanup {
                phase: MirCleanupPhase::TaskCancellation,
                ..
            }
        ) {
            None
        } else {
            self.cleanup_retention(source)?
        };

        let outcome = outcome.with_retention(retention);

        let reports = matches!(
            operation,
            MirOperationKind::Async(bray_ir::MirAsyncOperation::ResolveInactiveFrame { .. })
        );

        self.push_operation(block, Self::retained_source(source), operation, None)?;

        let completed = outcome.check(&mut self.builder, block, source, reports)?;

        if local {
            self.finish_finalizer_outcome(completed, source, &outcome, None, &mut None)
        } else {
            Ok(completed)
        }
    }

    fn push_inactive_cleanup(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: MirPlace,
    ) -> Result<MirBlockId, LoweringError> {
        let occurrence = self
            .cleanup_occurrence
            .expect("inactive capture cleanup retains its ownership-end occurrence");

        let local = self.cleanup_outcome.is_none();

        let outcome = match &self.cleanup_outcome {
            // Nested resolution shares the enclosing outcome's immutable storage paths.
            Some(outcome) => outcome.clone(),
            None => self.create_cleanup_outcome(block, source)?,
        };

        let awaited = self.lower_awaited_frame(
            occurrence,
            MirOperand::Move(place),
            None,
            block,
            Self::retained_source(source),
        )?;

        let block = awaited
            .block
            .expect("inactive capture cleanup resumes its enclosing owner");

        let block = outcome.check_abandonment(&mut self.builder, block, source)?;

        if local {
            self.finish_finalizer_outcome(block, source, &outcome, None, &mut None)
        } else {
            Ok(block)
        }
    }

    fn push_finalizer(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: MirPlace,
        callable: LifecycleCallable,
    ) -> Result<MirBlockId, LoweringError> {
        let local = self.cleanup_outcome.is_none();

        let outcome = match &self.cleanup_outcome {
            // Nested resolution shares the enclosing outcome's immutable storage paths.
            Some(outcome) => outcome.clone(),
            None => self.create_cleanup_outcome(block, source)?,
        };

        let invocation = callable.result;

        let receiver = self.input.semantic_values().type_data(callable.receiver);

        let borrow = match receiver {
            bray_symbols::TypeData::Borrow { kind, .. } => Some(*kind),
            _ => None,
        };

        let value = crate::lifecycle_call::lower_lifecycle_call(
            MirCallableReference::new(callable.callable, callable.abi),
            None,
            callable.receiver,
            Self::retained_place(&place),
            borrow,
            invocation,
            true,
            None,
            callable.phase_behaviors.clone(),
            |operation, ty| {
                self.push_operation(block, Self::retained_source(source), operation, ty)
            },
        )?;

        let (block, value) = match invocation {
            bray_bound_tree::BoundCallResult::Immediate(_) => (block, MirOperand::Value(value)),
            bray_bound_tree::BoundCallResult::LazyFuture(_) => {
                let occurrence = self
                    .cleanup_occurrence
                    .expect("async finalization retains its ownership-end occurrence");

                let awaited = self.lower_awaited_frame(
                    occurrence,
                    MirOperand::Value(value),
                    Some(invocation.completion_type()),
                    block,
                    Self::retained_source(source),
                )?;

                (
                    awaited
                        .block
                        .expect("shielded finalization resumes cleanup"),
                    awaited
                        .value
                        .expect("shielded finalization publishes its completion result"),
                )
            }
        };

        let retention = self.lifecycle_retention(source, invocation)?;

        let outcome = outcome.with_retention(retention);

        let payloads = self.input.available_compiler_known_symbols().result_payloads(
            self.input.semantic_values(),
            callable.result.completion_type(),
        );

        let (block, abandoned) = outcome.retain_finalizer_result(
            &mut self.builder,
            block,
            source,
            value,
            &place,
            (
                MirCallableReference::new(callable.callable, callable.abi),
                invocation,
            ),
            payloads,
            self.input.dependency_contracts().lifecycle_dependencies()[&callable.callable]
                .completion_reports()
                .is_some(),
        )?;

        if local && self.ordinary_cleanup_failure.is_some() {
            let mut abandoned = Some(abandoned);
            let completed = self.finish_finalizer_outcome(block, source, &outcome, Some(&place), &mut abandoned)?;

            return self.destroy_finalized_owner(completed, source, place, abandoned);
        }

        // Keep the owner broadcastable throughout finalizer mutation. Destruction
        // retires its guard only after every finalizer outcome has reached this point.
        self.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Destroy {
                collection: None,
                place,
                abandoned: Some(abandoned),
            },
            None,
        )?;

        let block = outcome.check(&mut self.builder, block, source, false)?;

        if local {
            self.finish_finalizer_outcome(block, source, &outcome, None, &mut None)
        } else {
            Ok(block)
        }
    }

    pub(super) fn destroy_finalized_owner(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: MirPlace,
        abandoned: Option<MirOperand>,
    ) -> Result<MirBlockId, LoweringError> {
        let abandoned = match abandoned {
            Some(abandoned) => abandoned,
            None => MirOperand::Immediate {
                value: bray_ir::MirImmediateValue::Boolean(true),
                ty: self.representation_type(bray_compiler_known::RepresentationRole::ScalarBool)?,
            },
        };

        self.resolve_structural_cleanup(
            block,
            source,
            MirOperationKind::Destroy {
                collection: None,
                place,
                abandoned: Some(abandoned),
            },
        )
    }

    pub(in crate::lowering) fn finish_finalizer_outcome(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        outcome: &CleanupOutcome,
        failed_finalizer: Option<&MirPlace>,
        value: &mut Option<MirOperand>,
    ) -> Result<MirBlockId, LoweringError> {
        // Failure handlers own their report storage independently of this local outcome.
        let Some(super::CleanupFailureTargets { panicked, cancelled, report }) = self.register_cleanup_continuation(source, failed_finalizer)? else {
            let impossible = self.builder.push_block(
                Self::retained_source(source),
                self.builder.block_kind(block),
            )?;

            self.set_terminator(
                impossible,
                Self::retained_source(source),
                bray_ir::MirTerminatorKind::Unreachable,
            )?;

            let completed = outcome.dispatch(
                &mut self.builder, block, source, impossible, impossible, value,
            )?;

            return self.forward_cleanup_incidents(completed, source, outcome, value);
        };

        let mut transfers = [panicked, cancelled];

        for target in &mut transfers {
            let transfer = self.builder.push_block(
                Self::retained_source(source),
                self.builder.block_kind(block),
            )?;

            self.push_operation(
                transfer,
                Self::retained_source(source),
                MirOperationKind::Store {
                    kind: bray_ir::MirStoreKind::Initialize,
                    destination: Self::retained_place(&report),
                    value: outcome.report(),
                },
                None,
            )?;

            crate::continuation::transfer_cleanup(
                &mut self.builder,
                transfer,
                source,
                MirEdge::new(*target, []),
            );

            *target = transfer;
        }

        let [panicked, cancelled] = transfers;

        let completed = outcome.dispatch(
            &mut self.builder,
            block,
            source,
            panicked,
            cancelled,
            value,
        )?;

        self.forward_cleanup_incidents(completed, source, outcome, value)
    }
}
