use std::sync::Arc;

use crate::{MirBlockId, MirStorageId};

/// A point of a body where control leaves a lexical scope, so nothing may reach the storage of that scope anymore.
///
/// Only the body check reads these points. They are no operations, because leaving a scope does nothing at run time
/// besides the cleanup that stands in front of it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirScopeEnd {
    block: MirBlockId,
    position: usize,
    storages: Arc<[MirStorageId]>,
}

impl MirScopeEnd {
    /// Marks the end of a scope in a block, in front of the operation at `position` or else on the way out of the block.
    /// The terminator can still move a value out of a scope that ends there.
    pub const fn new(block: MirBlockId, position: usize, storages: Arc<[MirStorageId]>) -> Self {
        Self { block, position, storages }
    }

    /// Returns the block in which the scope ends.
    pub const fn block(&self) -> MirBlockId {
        self.block
    }

    /// Returns how many operations of the block run before the scope ends.
    pub const fn position(&self) -> usize {
        self.position
    }

    /// Returns the storage that belongs to the scope.
    pub fn storages(&self) -> &[MirStorageId] {
        &self.storages
    }
}
