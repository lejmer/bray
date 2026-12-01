use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirAsyncOperation, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge, MirOperand,
    MirOperationKind, MirPatternPredicate, MirPlace, MirProjectionKind, MirRuntimeReference,
    MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnitBuilder,
};
use bray_runtime_interface::RuntimeAbiRole;

use super::super::{SyntheticLowerer, SyntheticLoweringContext, SyntheticLoweringError};

impl<C: SyntheticLoweringContext + ?Sized> SyntheticLowerer<'_, C> {
    pub(super) fn push_task_resolution(
        &self,
        builder: &mut MirUnitBuilder,
        block: bray_ir::MirBlockId,
        source: &MirSourceAnchor,
        task: MirPlace,
        runtime_abi: bray_runtime_interface::RuntimeAbiVersion,
        outcome: &crate::cleanup_outcome::CleanupOutcome,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        let values = self.context.semantic_values();
        let symbols = self.context.compiler_known_symbols();

        let completion = symbols
            .unary_representation_argument(values, RepresentationRole::Task, task.ty())
            .unwrap_or_else(|| {
                panic!(
                    "task type {:?} must provide its completion argument",
                    task.ty()
                )
            });

        let result = symbols
            .unary_representation_type(values, RepresentationRole::RunResult, completion)
            .map_err(SyntheticLoweringError::SemanticValue)?
            .unwrap_or_else(|| {
                panic!("completion type {completion:?} must have a run-result representation")
            });

        let representation = symbols
            .run_result_representation()
            .expect("compiler-known symbols must provide the run-result representation");

        let variants = bray_ir::MirRunResultVariants::new(
            representation.completed_variant(),
            representation.panicked_variant(),
            representation.cancelled_variant(),
        );

        let resolved = builder
            .push_operation(
                block,
                source.clone(),
                MirOperationKind::Async(MirAsyncOperation::ResolveTask {
                    task,
                    variants,
                    runtime: MirRuntimeReference::new(RuntimeAbiRole::TaskResolution, runtime_abi),
                }),
                Some(result),
            )
            .map_err(|cause| self.capacity_error(cause))?;

        let resolved = resolved
            .result()
            .expect("value-producing MIR operation must publish a result");

        let storage = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, result)
            .map_err(|cause| self.capacity_error(cause))?;

        let place = MirPlace::new(storage, [], result);
        let region = builder.block_kind(block);

        self.push_lifecycle_operation(
            builder,
            block,
            source,
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: place.clone(),
                value: MirOperand::Value(resolved),
            },
        )?;

        // The caller continues in the region that requested the resolution.
        let completed = self.push_cleanup_block(builder, source, region)?;
        let panicked = self.push_cleanup_block(builder, source, region)?;
        let settled = self.push_cleanup_block(builder, source, region)?;

        builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::PatternBranch {
                subject: MirOperand::Copy(place.clone()),
                predicate: MirPatternPredicate::ActiveUnionVariant(variants.panicked()),
                matched: MirEdge::new(panicked, []),
                unmatched: MirEdge::new(settled, []),
            },
        );

        // An unobserved child panic propagates from an ordinary exit and is
        // suppressed beneath an exit that is already panicking or cancelling.
        let report = self
            .context
            .representation_type(RepresentationRole::PanicReport)?;

        let report = place.project(
            MirProjectionKind::ActiveUnionPayloadField {
                variant: variants.panicked(),
                field: representation.panicked_field(),
            },
            report,
        );

        outcome
            .retain_child_panic(
                builder,
                panicked,
                source,
                MirEdge::new(completed, []),
                MirOperand::Move(report),
            )
            .map_err(|cause| self.capacity_error(cause))?;

        // The run result can own inactive futures. They receive their cancellation
        // broadcast before lifecycle resolution, as every owned value does.
        let broadcast = self.push_cleanup_block(builder, source, MirBlockKind::CleanupBroadcast)?;
        let resolution = self.push_cleanup_block(builder, source, MirBlockKind::LifecycleResolution)?;

        builder.set_terminator(
            settled,
            source.clone(),
            MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(
                MirCleanupPhase::TaskCancellation,
                MirEdge::new(broadcast, []),
            )),
        );

        self.push_lifecycle_operation(
            builder,
            broadcast,
            source,
            MirOperationKind::Cleanup {
                collection: None,
                phase: MirCleanupPhase::TaskCancellation,
                place: place.clone(),
            },
        )?;

        let broadcast = outcome
            .check(builder, broadcast, source, false)
            .map_err(|cause| self.capacity_error(cause))?;

        builder.set_terminator(
            broadcast,
            source.clone(),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(resolution, []),
            )),
        );

        self.push_lifecycle_operation(
            builder,
            resolution,
            source,
            MirOperationKind::Cleanup {
                collection: None,
                phase: MirCleanupPhase::LifecycleResolution,
                place,
            },
        )?;

        let resolution = outcome
            .check(builder, resolution, source, false)
            .map_err(|cause| self.capacity_error(cause))?;

        builder.set_terminator(
            resolution,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(completed, [])),
        );

        Ok(completed)
    }

    fn push_cleanup_block(
        &self,
        builder: &mut MirUnitBuilder,
        source: &MirSourceAnchor,
        kind: MirBlockKind,
    ) -> Result<bray_ir::MirBlockId, C::Error> {
        builder
            .push_block(source.clone(), kind)
            .map_err(|cause| self.capacity_error(cause))
    }
}
