use std::collections::BTreeSet;

use bray_ir::MirValueId;
use bray_symbols::ConstantValueKind;

use crate::constant::integer_to_usize;
use crate::flow::paths::MovePathId;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Where a body got a pointer to raw memory, which says what can reach the memory besides the pointer.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Origin {
    /// The body allocated the memory.
    Allocation(MirValueId),
    /// A call gave the memory to the body with this result. Code outside the body may know it too, unless the call
    /// promises that the body owns it.
    Given(MirValueId),
    /// The memory is a storage of the body itself.
    Storage(MovePathId),
    /// What a storage held when the body started, or got from other code, leads to the memory.
    Reached(MovePathId),
    /// Code outside the body may know the memory.
    Outside,
    /// The memory may be any other memory, because the check doesn't follow which pointer this is.
    Anywhere,
}

impl Origin {
    /// Whether only the body can reach the memory, when nothing in `shared` is handed to other code.
    fn is_private(self, shared: &Origins) -> bool {
        matches!(self, Self::Allocation(_) | Self::Storage(_)) && !shared.contains(&self)
    }

    /// Whether two pointers may lead to the same memory, after the body has handed `shared` to other code.
    pub(super) fn may_overlap(self, other: Self, shared: &Origins) -> bool {
        self == other
            || [self, other].contains(&Self::Anywhere)
            || !self.is_private(shared) && !other.is_private(shared)
    }
}

/// Whether a pointer to some memory was made from a pointer that other code got. Other code changes only what it
/// reaches through the pointers that it got, even where another pointer leads to the same memory.
pub(super) fn is_handed_over(memory: &Origins, handed: &Origins) -> bool {
    !memory.is_disjoint(handed)
        || !memory.is_empty() && handed.contains(&Origin::Anywhere)
        || !handed.is_empty() && memory.contains(&Origin::Anywhere)
}

/// Whether two pointers may lead to the same memory, after the body has handed `shared` to other code.
pub(super) fn may_overlap(left: &Origins, right: &Origins, shared: &Origins) -> bool {
    left.iter()
        .any(|left| right.iter().any(|right| left.may_overlap(*right, shared)))
}

/// Whether code outside the body may know memory, after the body has handed `shared` to other code.
pub(super) fn is_known_outside(origins: &Origins, shared: &Origins) -> bool {
    origins
        .iter()
        .any(|origin| matches!(origin, Origin::Outside | Origin::Anywhere) || shared.contains(origin))
}

pub(super) type Origins = BTreeSet<Origin>;

/// The values from a pointer on that a claim speaks of or that an access reaches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Extent {
    pub(super) pointer: ExecutionCondition,
    /// How many values, or `None` for one.
    pub(super) count: Option<ExecutionCondition>,
}

impl Extent {
    /// Whether these values include every one of `other`.
    pub(super) fn covers(&self, other: &Self) -> bool {
        let known = |extent: &Self| match &extent.count {
            None => Some(1),
            Some(count) => match count.kind() {
                ExecutionConditionKind::Literal(value) => match value.kind() {
                    ConstantValueKind::Integer(value) => integer_to_usize(value),
                    _ => None,
                },
                _ => None,
            },
        };

        self.pointer == other.pointer
            && (self.count == other.count || known(self).zip(known(other)).is_some_and(|(this, other)| this >= other))
    }
}
