use bray_symbols::TypeId;

use crate::{MirOperand, MirOperationId, MirPatternPredicate, MirPlace, MirProjectionKind, MirStorageId};

/// The cleanup that the flow checker decides for each scope exit of one body.
///
/// Lowering places a cleanup candidate for every owner whose scope ends at an exit. Cleanup elaboration replaces the
/// candidates of each exit with the value ends the plan lists, and keeps a drop flag for each flagged place.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MirCleanupPlan {
    exits: Box<[MirExitCleanup]>,
    flags: Box<[MirDropFlag]>,
}

impl MirCleanupPlan {
    /// Creates a plan. Every flag an end names must be one of `flags`.
    pub fn new(exits: impl IntoIterator<Item = MirExitCleanup>, flags: impl IntoIterator<Item = MirDropFlag>) -> Self {
        let plan = Self {
            exits: exits.into_iter().collect(),
            flags: flags.into_iter().collect(),
        };

        let mut pending = plan.exits.iter().flat_map(|exit| exit.ends.iter()).collect::<Vec<_>>();

        while let Some(end) = pending.pop() {
            assert!(
                end.flag.is_none_or(|flag| flag < plan.flags.len()),
                "the end of {:?} names drop flag {:?} outside the plan's {} flags",
                end.place,
                end.flag,
                plan.flags.len()
            );

            match &end.action {
                MirEndAction::Elements(elements) => pending.extend(elements.ends.iter()),
                MirEndAction::OwnedTarget(ends) => pending.extend(ends),
                MirEndAction::Matched(matched) => pending.extend(matched.ends.iter()),
                MirEndAction::Cleanup | MirEndAction::Destroy | MirEndAction::ReleaseStorage => {}
            }
        }

        plan
    }

    /// Returns the cleanup of each scope exit.
    pub fn exits(&self) -> &[MirExitCleanup] {
        &self.exits
    }

    /// Returns the places whose end a drop flag decides at run time. An end names its flag by its index here.
    pub fn flags(&self) -> &[MirDropFlag] {
        &self.flags
    }
}

/// The cleanup of one scope exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirExitCleanup {
    candidates: Box<[MirOperationId]>,
    ends: Box<[MirValueEnd]>,
}

impl MirExitCleanup {
    /// Creates the cleanup of an exit from its consecutive candidates and the ends that replace them.
    pub fn new(
        candidates: impl IntoIterator<Item = MirOperationId>,
        ends: impl IntoIterator<Item = MirValueEnd>,
    ) -> Self {
        let exit = Self {
            candidates: candidates.into_iter().collect(),
            ends: ends.into_iter().collect(),
        };

        assert!(!exit.candidates.is_empty(), "a scope exit has at least one cleanup candidate");

        exit
    }

    /// Returns the exit's cleanup candidates, in body order.
    pub fn candidates(&self) -> &[MirOperationId] {
        &self.candidates
    }

    /// Returns the values that may end at the exit, in the order they end.
    pub fn ends(&self) -> &[MirValueEnd] {
        &self.ends
    }
}

/// What the end of a value runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MirEndAction {
    /// The exit's cleanup phase of the whole value.
    Cleanup,
    /// Only the destruction, because the value's finalizer step has nothing to do.
    Destroy,
    /// Only the release of an owned indirection's storage, because its target was moved out or has ended by its parts.
    ReleaseStorage,
    /// The ends of what is left of an owned indirection's target, because the body moves parts of it out. Their places
    /// start at the target: their storage is the owner's, and their projections continue from the target.
    OwnedTarget(Box<[MirValueEnd]>),
    /// The ends of each element of an array, because the body moves some elements out.
    Elements(MirElementEnds),
    /// The ends of some parts of the value, which exist only where the value matches a pattern, such as the payload of
    /// one union variant or the contents of a present nullable.
    Matched(MirMatchedEnds),
}

impl MirEndAction {
    /// Returns whether the value ends by the ends of its parts rather than as a whole.
    pub(super) const fn ends_parts(&self) -> bool {
        matches!(self, Self::Elements(_) | Self::Matched(_) | Self::OwnedTarget(_))
    }
}

/// The ends of the parts that a value holds only where it matches a pattern.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirMatchedEnds {
    predicate: MirPatternPredicate,
    ends: Box<[MirValueEnd]>,
}

impl MirMatchedEnds {
    /// Creates the ends that run where the value matches `predicate`. Their places start where the value's own place
    /// starts.
    pub fn new(predicate: MirPatternPredicate, ends: impl IntoIterator<Item = MirValueEnd>) -> Self {
        Self { predicate, ends: ends.into_iter().collect() }
    }

    /// Returns the pattern the value matches where the ends run.
    pub const fn predicate(&self) -> MirPatternPredicate {
        self.predicate
    }

    /// Returns the ends, in the order they run.
    pub fn ends(&self) -> &[MirValueEnd] {
        &self.ends
    }
}

/// How each element of an array ends, from the last element to the first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirElementEnds {
    element: TypeId,
    borrow: TypeId,
    ends: Box<[MirValueEnd]>,
}

impl MirElementEnds {
    /// Creates the ends of each element of an array. `element` is the element type, and `borrow` the type of a shared
    /// borrow of the array, which reads its length. The place of each end starts at the element: its storage is the
    /// array's, and its projections continue from the element.
    pub fn new(element: TypeId, borrow: TypeId, ends: impl IntoIterator<Item = MirValueEnd>) -> Self {
        Self { element, borrow, ends: ends.into_iter().collect() }
    }

    /// Returns the element type.
    pub const fn element(&self) -> TypeId {
        self.element
    }

    /// Returns the type of a shared borrow of the array.
    pub const fn borrow(&self) -> TypeId {
        self.borrow
    }

    /// Returns the ends of one element, in the order they run, with places that start at the element.
    pub fn ends(&self) -> &[MirValueEnd] {
        &self.ends
    }
}

/// The end of one value at a scope exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirValueEnd {
    place: MirPlace,
    flag: Option<usize>,
    action: MirEndAction,
}

impl MirValueEnd {
    /// Creates the end of the value in `place`. A flagged value ends only where its drop flag says it holds one.
    pub const fn new(place: MirPlace, flag: Option<usize>, action: MirEndAction) -> Self {
        Self { place, flag, action }
    }

    /// Returns the place whose value ends.
    pub const fn place(&self) -> &MirPlace {
        &self.place
    }

    /// Returns the index of the drop flag that decides the end at run time, if any.
    pub const fn flag(&self) -> Option<usize> {
        self.flag
    }

    /// Returns what the end runs.
    pub const fn action(&self) -> &MirEndAction {
        &self.action
    }
}

/// A place whose value a drop flag follows at run time.
///
/// The steps lead from the storage to the place. Below an array, one step stands for every element, and the flag holds
/// one entry for each element there, so a flag below `n` such steps is an `n`-dimensional array of booleans.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirDropFlag {
    storage: MirStorageId,
    steps: Box<[MirDropFlagStep]>,
}

impl MirDropFlag {
    /// Creates the drop flag of the place the steps reach from `storage`.
    pub fn new(storage: MirStorageId, steps: impl IntoIterator<Item = MirDropFlagStep>) -> Self {
        Self { storage, steps: steps.into_iter().collect() }
    }

    /// Returns the storage of the flagged place.
    pub const fn storage(&self) -> MirStorageId {
        self.storage
    }

    /// Returns the steps from the storage to the flagged place.
    pub fn steps(&self) -> &[MirDropFlagStep] {
        &self.steps
    }
}

/// One step from a storage to a flagged place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MirDropFlagStep {
    /// A fixed part of the value, such as a field.
    Part(MirProjectionKind),
    /// Any element of an array. `flags` is the type of the flag's array of entries for these elements.
    Element {
        /// The array of flag entries, one for each element.
        flags: TypeId,
    },
}

/// The scalars that cleanup elaboration builds drop flags and element loops from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirCleanupScalars {
    /// The boolean type of a drop flag entry.
    pub flag: TypeId,
    /// The integer zero of the type of array lengths.
    pub zero: MirOperand,
    /// The integer one of the type of array lengths.
    pub one: MirOperand,
}
