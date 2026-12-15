use bray_bound_tree::{StorageIdentity, StorageIdentityId};
use bray_ir::{
    MirBlockKind, MirCleanupContinuation, MirCleanupPhase, MirOperationKind, MirSourceAnchor, MirTerminatorKind,
};

use crate::input::LoweringInput;
use crate::lowering::LoweringError;
use crate::lowering::lowerer::Lowerer;

/// Returns the receiver of the lowered unit when the unit is a destructor's body. Its owner ends it after the body.
pub(in crate::lowering) fn consumed_receiver(input: &LoweringInput<'_>) -> Option<StorageIdentityId> {
    let key = input.unit().key();

    if key.kind() != bray_bound_tree::BoundUnitKind::CallableBody
        || key.declared_owner().kind() != bray_symbols::SymbolKind::Destructor
    {
        return None;
    }

    let receiver = input
        .storage_plan()
        .identity_entries()
        .find_map(|(id, identity)| matches!(identity, StorageIdentity::Receiver(_)).then_some(id))
        .expect("a checked destructor retains its consuming receiver");

    Some(receiver)
}

impl Lowerer<'_> {
    /// Adds the cleanup of a destructor's receiver, which follows every exit of the body.
    pub(in crate::lowering) fn push_receiver_cleanup(
        &mut self,
        source: &MirSourceAnchor,
    ) -> Result<Option<MirCleanupContinuation>, LoweringError> {
        let Some(receiver) = self.consumed_receiver.filter(|receiver| {
            self.input
                .owner_cleanup_phases(*receiver)
                .is_some_and(bray_bound_tree::AsyncCleanupPhases::includes_lifecycle)
        }) else {
            return Ok(None);
        };

        let access = self
            .input
            .storage_plan()
            .root_access(receiver)
            .expect("a checked destructor can reach its receiver");

        let place = self.place_for_access(access, false)?;
        let storage = place.storage();

        let tail = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        // The owner runs this cleanup, so it names its own collection.
        self.builder.push_operation(
            tail,
            Self::retained_source(source),
            MirOperationKind::Cleanup {
                phase: MirCleanupPhase::LifecycleResolution,
                place,
                collection: None,
            },
            None,
        )?;

        self.builder.mark_cleanup_candidate(tail, bray_ir::MirCleanupExit::Enclosing);

        self.builder.set_terminator(
            tail,
            Self::retained_source(source),
            MirTerminatorKind::Return { value: None, report: None },
        );

        Ok(Some(MirCleanupContinuation::new(storage, tail)))
    }
}
