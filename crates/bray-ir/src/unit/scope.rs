use std::sync::Arc;

use bray_symbols::TypeId;

use crate::{MirBlockId, MirStorageId};

/// A point of a body where control leaves a lexical scope, so nothing may reach the storage of that scope anymore.
///
/// Only the flow checker reads these points. They are no operations, because leaving a scope does nothing at run time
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

/// What the flow checker has to prove at the end of a block.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirRequiredProof {
    /// Control never reaches the block, which stands in for the missing else body of a conditional or a loop that
    /// produces a value.
    NoElseBody,
    /// Control never reaches the block, which stands in for the missing result at the end of a callable body that has to
    /// return one.
    NoResult,
    /// The source that an array generator iterates over has as many elements as the array.
    SourceFillsArray {
        /// The storage of the cursor over the source, which hasn't given an element yet where the block ends.
        cursor: MirStorageId,
        /// The type of the source.
        source: TypeId,
        /// The type of the array.
        array: TypeId,
    },
    /// The iteration of an array generator that ends with the block added exactly one element.
    OneYield {
        /// The storage that counts the elements of the iteration.
        yields: MirStorageId,
        /// The type of the generated array.
        array: TypeId,
    },
    /// Control never reaches the block, which ends an array generator with a `break`.
    NoBreak {
        /// The type of the generated array.
        array: TypeId,
    },
}

impl MirRequiredProof {
    /// Returns the storage whose value the proof reads at the end of its block.
    pub const fn storage(&self) -> Option<MirStorageId> {
        match self {
            Self::SourceFillsArray { cursor: storage, .. } | Self::OneYield { yields: storage, .. } => Some(*storage),
            Self::NoElseBody | Self::NoResult | Self::NoBreak { .. } => None,
        }
    }
}

/// How control leaves the scopes whose owners a cleanup candidate ends.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirCleanupExit {
    /// Control goes on in the body or completes it without a result that could be an error, or an assignment replaces
    /// a value.
    Successful,
    /// The callable completes with the value in this storage. The exit fails when that value is known to be an error.
    Returning(MirStorageId),
    /// A panic or a cancellation.
    Failing,
    /// The end of an enclosing value goes on: a destructor's receiver leaves its remaining parts to its owner, and the
    /// exit where that value ended already decided how they end.
    Enclosing,
}
