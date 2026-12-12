use std::collections::BTreeMap;
use std::sync::Arc;

use crate::unit::local_id_remap::MirLocalIdMapping;
use crate::{MirBlockId, MirPlace, MirStorageId};

/// One exit of a destructor's body that leaves its receiver to the owner, and the cleanup that continues there.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MirCleanupEntry {
    handoff: MirBlockId,
    tail: MirBlockId,
}

impl MirCleanupEntry {
    /// Creates an entry from the block that returns to the owner and the block where the receiver's cleanup starts.
    pub const fn new(handoff: MirBlockId, tail: MirBlockId) -> Self {
        Self { handoff, tail }
    }

    /// Returns the block that returns to the owner.
    pub const fn handoff(self) -> MirBlockId {
        self.handoff
    }

    /// Returns the block where the receiver's cleanup starts.
    pub const fn tail(self) -> MirBlockId {
        self.tail
    }
}

/// The cleanup of a destructor's receiver, which its owner runs after the body returns.
///
/// Inside the unit, control continues from each hand-off into its tail. The body and the tail may share storage, so the
/// owner keeps a record of it and lends the record to the body. Until that record is laid out, the shared storage
/// belongs to the unit and no selector exists. The body then stores the number of the entry it leaves through in the
/// selector. Entries count from one, and zero means that the receiver has no cleanup left.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirCleanupContinuation {
    receiver: MirStorageId,
    selector: Option<MirPlace>,
    entries: Arc<[MirCleanupEntry]>,
}

impl MirCleanupContinuation {
    /// Creates the cleanup of the value in `receiver`, before the owner's record is laid out.
    pub fn new(receiver: MirStorageId, entries: impl IntoIterator<Item = MirCleanupEntry>) -> Self {
        Self {
            receiver,
            selector: None,
            entries: entries.into_iter().collect(),
        }
    }

    /// Records the place of the entry selector in the laid out record.
    pub fn with_selector(mut self, selector: MirPlace) -> Self {
        self.selector = Some(selector);

        self
    }

    /// Returns the storage of the receiver, which the body borrows from its owner.
    pub const fn receiver(&self) -> MirStorageId {
        self.receiver
    }

    /// Returns the place of the entry selector in the owner's record, or `None` before the record is laid out.
    pub const fn selector(&self) -> Option<&MirPlace> {
        self.selector.as_ref()
    }

    /// Returns the entries, in the order the selector counts them.
    pub fn entries(&self) -> &[MirCleanupEntry] {
        &self.entries
    }

    /// Returns where control continues after a block that hands the receiver to its owner.
    pub fn tail(&self, handoff: MirBlockId) -> Option<MirBlockId> {
        self.entries
            .iter()
            .find(|entry| entry.handoff == handoff)
            .map(|entry| entry.tail)
    }

    /// Returns the edges from each hand-off to its tail, in the form [`reachable_blocks`](crate::reachable_blocks) takes.
    pub fn handoffs(&self) -> BTreeMap<MirBlockId, Vec<MirBlockId>> {
        self.entries.iter().map(|entry| (entry.handoff, vec![entry.tail])).collect()
    }

    pub(crate) fn remap_local_ids(&mut self, mappings: &impl MirLocalIdMapping) {
        self.receiver = mappings.storage(self.receiver);

        if let Some(selector) = &mut self.selector {
            selector.remap_local_ids(mappings);
        }

        for entry in Arc::make_mut(&mut self.entries) {
            entry.handoff = mappings.block(entry.handoff);
            entry.tail = mappings.block(entry.tail);
        }
    }
}
