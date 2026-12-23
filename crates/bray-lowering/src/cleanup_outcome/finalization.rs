use super::model::CleanupOutcome;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCapacityError, MirCleanupEdge, MirCleanupPhase, MirEdge, MirOperand, MirOperationKind,
    MirPlace, MirRuntimeReference, MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnitBuilder,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::{CallableDefinitionId, CompilerKnownResultRepresentation, TypeId};

impl CleanupOutcome {
    /// Reports a completed finalizer's error at once and retains every failed-call outcome.
    /// `fallible` names the finalizer that can return an error, with the types and the representation of its result.
    pub(crate) fn retain_finalizer_result(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: MirOperand,
        owner: &MirPlace,
        fallible: Option<(CallableDefinitionId, ([TypeId; 2], CompilerKnownResultRepresentation))>,
    ) -> Result<(MirBlockId, MirOperand), MirCapacityError> {
        let (completed, value, failed) = self.check_completion(builder, block, source, Some(value))?;

        let value = value.expect("completed finalizer retains its result");
        let continuation = builder.push_block(source.clone(), builder.block_kind(block))?;

        let abandoned = builder.push_block_parameter(continuation, source.clone(), self.boolean)?;

        builder.set_terminator(
            failed,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(continuation, [Self::boolean(true, self.boolean)])),
        );

        if let Some((finalizer, (types, representation))) = fallible {
            let (branch, [(success, _), (error, incident)]) =
                crate::operand::branch_result(builder, completed, source, value, types, representation)?;

            builder.set_terminator(completed, source.clone(), branch);

            let error = self.report_incident(builder, error, source, incident, finalizer)?;

            for branch in [success, error] {
                builder.set_terminator(
                    branch,
                    source.clone(),
                    MirTerminatorKind::Goto(MirEdge::new(continuation, [Self::boolean(branch == error, self.boolean)])),
                );
            }
        } else {
            builder.set_terminator(
                completed,
                source.clone(),
                MirTerminatorKind::Goto(MirEdge::new(continuation, [Self::boolean(false, self.boolean)])),
            );
        }

        let pending = builder.push_block(source.clone(), builder.block_kind(continuation))?;
        let destruction = builder.push_block(source.clone(), builder.block_kind(continuation))?;

        let disposition = builder.push_block_parameter(destruction, source.clone(), self.boolean)?;

        builder.set_terminator(
            continuation,
            source.clone(),
            MirTerminatorKind::Branch {
                condition: MirOperand::Value(abandoned),
                then_edge: MirEdge::new(pending, []),
                else_edge: MirEdge::new(destruction, [Self::boolean(false, self.boolean)]),
            },
        );

        // Finalizer mutation can introduce child runs after the earlier broadcast.
        // Resolve that current graph before terminal-only destruction starts.
        let pending = self.resolve(
            builder,
            pending,
            source,
            owner,
            MirOperationKind::Quiesce { place: owner.clone(), collection: None },
        )?;

        builder.set_terminator(
            pending,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(destruction, [Self::boolean(true, self.boolean)])),
        );

        Ok((destruction, MirOperand::Value(disposition)))
    }

    /// Reports an error that no code receives. The report borrows the error, which then ends as a value does on a
    /// failing exit: its tasks are cancelled, then its finalizer and destructor run.
    pub(crate) fn report_incident(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        incident: MirOperand,
        declaration: CallableDefinitionId,
    ) -> Result<MirBlockId, MirCapacityError> {
        let ty = builder.operand_type(&incident);
        let storage = builder.push_storage(source.clone(), MirStorageKind::Temporary, ty)?;
        let place = MirPlace::new(storage, [], ty);

        builder.push_operation(
            block,
            source.clone(),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: place.clone(),
                value: incident,
            },
            None,
        )?;

        builder.push_operation(
            block,
            source.clone(),
            MirOperationKind::Async(bray_ir::MirAsyncOperation::ReportCleanupIncident {
                incident: place.clone(),
                declaration,
                runtime: MirRuntimeReference::new(RuntimeAbiRole::CleanupIncidentConsumer, self.runtime_abi),
            }),
            None,
        )?;

        self.resolve(
            builder,
            block,
            source,
            &place,
            MirOperationKind::Cleanup {
                phase: MirCleanupPhase::LifecycleResolution,
                place: place.clone(),
                collection: None,
            },
        )
    }

    /// Cancels the tasks of the value in `place`, then runs `resolution` on it.
    fn resolve(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        place: &MirPlace,
        resolution: MirOperationKind,
    ) -> Result<MirBlockId, MirCapacityError> {
        let broadcast = builder.push_block(source.clone(), MirBlockKind::CleanupBroadcast)?;
        let resolved = builder.push_block(source.clone(), MirBlockKind::LifecycleResolution)?;

        builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(
                MirCleanupPhase::TaskCancellation,
                MirEdge::new(broadcast, []),
            )),
        );

        builder.push_operation(
            broadcast,
            source.clone(),
            MirOperationKind::Cleanup {
                collection: None,
                phase: MirCleanupPhase::TaskCancellation,
                place: place.clone(),
            },
            None,
        )?;

        let broadcast = self.check(builder, broadcast, source)?;

        builder.set_terminator(
            broadcast,
            source.clone(),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(resolved, []),
            )),
        );

        builder.push_operation(resolved, source.clone(), resolution, None)?;

        // A failure of the resolution stays with the enclosing cleanup.
        self.check(builder, resolved, source)
    }
}
