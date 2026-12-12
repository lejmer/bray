use std::collections::BTreeMap;

use bray_bound_tree::{StorageIdentity, StorageIdentityId};
use bray_ir::{
    MirBlockId, MirBlockKind, MirCleanupContinuation, MirCleanupEntry, MirSourceAnchor, MirStorageId, MirTerminatorKind,
};

use crate::lowering::LoweringError;
use crate::lowering::lowerer::Lowerer;

/// The receiver of the destructor being lowered, which the destructor's owner ends after the body returns.
pub(in crate::lowering) struct ReceiverCleanup {
    identity: StorageIdentityId,
    entries: Vec<MirCleanupEntry>,
}

impl ReceiverCleanup {
    pub(in crate::lowering) const fn identity(&self) -> StorageIdentityId {
        self.identity
    }

    /// Returns the block that continues after `block` hands the receiver to its owner.
    pub(in crate::lowering) fn tail(&self, block: MirBlockId) -> Option<MirBlockId> {
        self.entries
            .iter()
            .find(|entry| entry.handoff() == block)
            .map(|entry| entry.tail())
    }

    /// Returns the cleanup that the lowered destructor leaves to its receiver's owner, if any.
    pub(in crate::lowering) fn continuation(
        self,
        storages: &BTreeMap<StorageIdentityId, MirStorageId>,
    ) -> Option<MirCleanupContinuation> {
        (!self.entries.is_empty()).then(|| {
            let storage = *storages
                .get(&self.identity)
                .expect("a destructor that hands off its receiver has storage for it");

            MirCleanupContinuation::new(storage, self.entries)
        })
    }
}

impl Lowerer<'_> {
    /// Returns the receiver of the lowered unit when the unit is a destructor's body.
    pub(in crate::lowering) fn consumed_receiver(&self) -> Option<ReceiverCleanup> {
        let key = self.input.unit().key();

        if key.kind() != bray_bound_tree::BoundUnitKind::CallableBody
            || key.declared_owner().kind() != bray_symbols::SymbolKind::Destructor
        {
            return None;
        }

        let identity = self
            .input
            .storage_plan()
            .identity_entries()
            .find_map(|(id, identity)| matches!(identity, StorageIdentity::Receiver(_)).then_some(id))
            .expect("a checked destructor retains its consuming receiver");

        Some(ReceiverCleanup { identity, entries: Vec::new() })
    }

    /// Hands the receiver to its owner at the end of `block` and returns the block where the owner continues its
    /// cleanup, inside the exit's collection.
    pub(in crate::lowering) fn hand_off_receiver(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, LoweringError> {
        let tail = self
            .builder
            .push_block(Self::retained_source(source), MirBlockKind::LifecycleResolution)?;

        self.receiver_cleanup
            .as_mut()
            .expect("only a destructor hands off its receiver")
            .entries
            .push(MirCleanupEntry::new(block, tail));

        self.cleanup_outcome
            .as_ref()
            .expect("the receiver's cleanup runs inside its exit's collection")
            .end_shield(&mut self.builder, block, source)?;

        self.builder.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Return { value: None, report: self.pending_report() },
        );

        self.cleanup_shield(tail, source, bray_runtime_interface::RuntimeAbiRole::CleanupShieldEnter)?;

        Ok(tail)
    }
}
