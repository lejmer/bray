//! Which memory a pointer leads into, and which memory a value owns, as far as the terms of a body tell.

use bray_bound_tree::StorageProjection;

use crate::ExecutionCondition;
use crate::flow::paths::MovePathId;
use crate::flow::terms::{BodyValueName, NamePoint};

/// The memory that a pointer leads into.
#[derive(Default)]
pub(super) struct PointedMemory {
    /// Pointers and references into the memory: the pointer itself, and what the body made it from.
    pub(super) pointers: Vec<ExecutionCondition>,
    /// The values whose types say that they own the memory.
    pub(super) owners: Vec<OwnPart>,
}

/// A value whose type says that it owns memory.
pub(super) struct MemoryOwner {
    /// Which value it is, when no other name leads to it.
    pub(super) part: Option<OwnPart>,
    /// Pointers and references into memory that the value lay in while it owned its own memory.
    pub(super) around: Vec<ExecutionCondition>,
}

/// A part of what a name of the body stands for, which no other name leads to.
pub(super) struct OwnPart {
    pub(super) root: BodyValueName,
    /// The storage that holds what the root stands for, when a storage does.
    pub(super) storage: Option<MovePathId>,
    /// The steps from the root to the part.
    pub(super) steps: Vec<StorageProjection>,
}

impl MemoryOwner {
    /// Whether a pointer leads to nothing that the type of the value says something about. A value never lies among the
    /// values that its type says its memory holds, or where its type says that no value needs cleanup. Two values never own
    /// the same memory at the same time.
    pub(super) fn is_apart(&self, memory: &PointedMemory) -> bool {
        let is_outside = self.around.iter().any(|pointer| memory.pointers.contains(pointer));

        is_outside
            || self
                .part
                .as_ref()
                .is_some_and(|part| memory.owners.iter().any(|owner| owner.is_beside(part)))
    }
}

impl OwnPart {
    /// Whether the body had both parts at one moment, and neither is a part of the other.
    fn is_beside(&self, other: &Self) -> bool {
        if self.root != other.root {
            return self.storage.is_some()
                && other.storage.is_some()
                && self.storage != other.storage
                && NamePoint::of(self.root) == NamePoint::of(other.root);
        }

        self.steps
            .iter()
            .zip(&other.steps)
            .find(|(step, other)| step != other)
            .is_some_and(|(step, other)| is_fixed(*step) && is_fixed(*other))
    }
}

/// Whether a step leads to a part that no other fixed step from the same value leads to.
const fn is_fixed(step: StorageProjection) -> bool {
    matches!(
        step,
        StorageProjection::ProductField(_)
            | StorageProjection::TupleElement(_)
            | StorageProjection::ElementFromStart(_)
            | StorageProjection::ActiveUnionPayloadField { .. }
    )
}
