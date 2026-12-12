use bray_bound_tree::BoundExpressionId;
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge, MirOperand, MirOperationKind, MirPlace,
    MirProjection, MirProjectionKind, MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind,
};
use bray_symbols::{BorrowKind, TypeData};

use super::LoweringError;
use super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(super) fn capture_replacement_place(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        place: MirPlace,
    ) -> Result<MirPlace, LoweringError> {
        if !place
            .projections()
            .iter()
            .any(|projection| projection.kind() == &MirProjectionKind::Dereference)
        {
            return Ok(place);
        }

        let original = self.ownership_place(&place);
        let access = place.access();
        let ty = place.ty();
        let source = self.expression_source(expression);
        let kind = BorrowKind::Mutable;

        let address_type = self
            .input
            .semantic_values()
            .intern_type(TypeData::Borrow { kind, target: ty })?;

        let address = self.push_typed_value_operation(
            expression,
            block,
            Self::retained_source(&source),
            MirOperationKind::Borrow { kind, place },
            address_type,
        )?;

        let storage = self
            .builder
            .push_address_storage(Self::retained_source(&source), address_type, original)?;

        self.builder.push_operation(
            block,
            Self::retained_source(&source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: MirPlace::new(storage, [], address_type),
                value: address,
            },
            None,
        )?;

        Ok(MirPlace::new(
            storage,
            [MirProjection::new(
                MirProjectionKind::Dereference,
                address_type,
                ty,
            )],
            ty,
        )
        .with_access(access))
    }

    pub(super) fn replace_value(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        destination: MirPlace,
        value: MirOperand,
    ) -> Result<MirBlockId, LoweringError> {
        // Reinitializing an already moved receiver does not start another destructor. Its executing destructor
        // retains the original allowance until it returns, and its tail ends the receiver.
        let receiver = destination.projections().is_empty()
            && self
                .consumed_receiver
                .is_some_and(|receiver| self.storages.get(&receiver) == Some(&destination.storage()));

        let phases = self.input_cleanup_phases(destination.ty());

        let Some(phases) = phases.filter(|_| !receiver) else {
            let ty = destination.ty();

            self.install_replacement(block, source, destination, value)?;

            if receiver {
                self.discharge_outgoing_owner(block, source, ty)?;
            }

            return Ok(block);
        };

        let storage =
            self.builder
                .push_storage(Self::retained_source(source), MirStorageKind::Temporary, destination.ty())?;

        let replacement = MirPlace::new(storage, [], destination.ty());

        // Materialize reads and ownership transfers before old-value cleanup can modify their source.
        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: Self::retained_place(&replacement),
                value,
            },
            None,
        )?;

        self.cleanup_outcome = Some(self.create_cleanup_outcome(block, source)?);

        let broadcast = self.begin_cleanup_broadcast(block, source)?;

        let lifecycle = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        let broadcast = if phases.includes_cancellation() {
            self.push_cleanup_candidates(
                broadcast,
                source,
                MirCleanupPhase::TaskCancellation,
                &[Self::retained_place(&destination)],
            )?
        } else {
            broadcast
        };

        self.builder.set_terminator(
            broadcast,
            Self::retained_source(source),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, []),
            )),
        );

        let lifecycle = if phases.includes_lifecycle() {
            self.push_cleanup_candidates(
                lifecycle,
                source,
                MirCleanupPhase::LifecycleResolution,
                &[Self::retained_place(&destination)],
            )?
        } else {
            lifecycle
        };

        self.install_replacement(lifecycle, source, destination, MirOperand::Move(replacement))?;

        let outcome = self.cleanup_outcome.take().unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingSemanticSelection {value:?}",
                value = expression
            )
        });

        self.finish_replacement_cleanup(lifecycle, source, &outcome)
    }

    pub(super) fn finish_replacement_cleanup(
        &mut self,
        lifecycle: MirBlockId,
        source: &MirSourceAnchor,
        outcome: &crate::cleanup_outcome::CleanupOutcome,
    ) -> Result<MirBlockId, LoweringError> {
        let report = self.representation_type(RepresentationRole::PanicReport)?;

        let installed = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        self.builder.set_terminator(
            lifecycle,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(installed, [])),
        );

        let panicked = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let cancelled = self.builder.push_block(Self::retained_source(source), MirBlockKind::Ordinary)?;

        let completed = outcome.dispatch(&mut self.builder, installed, source, panicked, cancelled, &mut None)?;

        self.finish_panic_to_active_catch(panicked, source, outcome.report(), report)?;

        self.finish_cancellation(cancelled, source, Some(outcome.report()))?;

        Ok(completed)
    }

    fn install_replacement(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        destination: MirPlace,
        value: MirOperand,
    ) -> Result<(), LoweringError> {
        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Store { kind: MirStoreKind::Assign, destination, value },
            None,
        )?;

        Ok(())
    }
}
