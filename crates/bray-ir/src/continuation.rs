use std::collections::BTreeMap;

use crate::unit::local_id_remap::MirLocalIdMapping;
use crate::{MirBlockId, MirStorageId, MirUnit, reachable_blocks};

/// The cleanup of a destructor's receiver, which its owner runs after the body ends.
///
/// Every exit of the body continues at the same tail, also one that leaves with a panic or a cancellation. The owner
/// takes that outcome the way it takes the outcome of every call, and the tail's cleanup reports to the owner.
///
/// The body and the tail may share storage, such as the drop flag of a part that only some exits moved out. The owner
/// keeps that storage in a record, which the body borrows as its second parameter. Until the record is laid out, the
/// storage belongs to the unit. A unit that shares none has no record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MirCleanupContinuation {
    receiver: MirStorageId,
    tail: MirBlockId,
    record: Option<MirStorageId>,
}

impl MirCleanupContinuation {
    /// Creates the cleanup of the value in `receiver`, which starts at `tail`, before the owner's record is laid out.
    pub const fn new(receiver: MirStorageId, tail: MirBlockId) -> Self {
        Self { receiver, tail, record: None }
    }

    /// Records the parameter through which the body borrows the owner's record.
    pub const fn with_record(mut self, record: Option<MirStorageId>) -> Self {
        self.record = record;

        self
    }

    /// Returns the storage of the receiver, which the body borrows from its owner.
    pub const fn receiver(&self) -> MirStorageId {
        self.receiver
    }

    /// Returns the block where the receiver's cleanup starts.
    pub const fn tail(&self) -> MirBlockId {
        self.tail
    }

    /// Returns the parameter through which the body borrows the owner's record, if the two share storage.
    pub const fn record(&self) -> Option<MirStorageId> {
        self.record
    }

    pub(crate) fn remap_local_ids(&mut self, mappings: &impl MirLocalIdMapping) {
        self.receiver = mappings.storage(self.receiver);
        self.tail = mappings.block(self.tail);
        self.record = self.record.map(|record| mappings.storage(record));
    }
}

impl MirUnit {
    /// Returns the edges from each block where a destructor's body ends to the cleanup of its receiver, in the form
    /// [`reachable_blocks`] takes. The unit of any other body has none.
    pub fn receiver_handoffs(&self) -> BTreeMap<MirBlockId, Vec<MirBlockId>> {
        let Some(continuation) = self.cleanup_continuation() else {
            return BTreeMap::new();
        };

        reachable_blocks(self, [self.entry()], &BTreeMap::new())
            .into_iter()
            .filter(|block| {
                self.block(*block)
                    .expect("a reachable block belongs to its unit")
                    .terminator()
                    .kind()
                    .leaves_unit()
            })
            .map(|block| (block, vec![continuation.tail()]))
            .collect()
    }
}
