use crate::{MirOperationId, MirPlace};

/// The cleanup that the body check decides for each scope exit of one body.
///
/// Lowering places a cleanup candidate for every owner whose scope ends at an exit. Cleanup elaboration replaces the
/// candidates of each exit with the value ends the plan lists, and keeps a drop flag for each flagged place.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MirCleanupPlan {
    exits: Box<[MirExitCleanup]>,
    flags: Box<[MirPlace]>,
}

impl MirCleanupPlan {
    /// Creates a plan. Every flag an end names must be one of `flags`.
    pub fn new(exits: impl IntoIterator<Item = MirExitCleanup>, flags: impl IntoIterator<Item = MirPlace>) -> Self {
        let plan = Self {
            exits: exits.into_iter().collect(),
            flags: flags.into_iter().collect(),
        };

        for end in plan.exits.iter().flat_map(|exit| exit.ends.iter()) {
            assert!(
                end.flag.is_none_or(|flag| flag < plan.flags.len()),
                "the end of {:?} names drop flag {:?} outside the plan's {} flags",
                end.place,
                end.flag,
                plan.flags.len()
            );
        }

        plan
    }

    /// Returns the cleanup of each scope exit.
    pub fn exits(&self) -> &[MirExitCleanup] {
        &self.exits
    }

    /// Returns the places whose end a drop flag decides at run time. An end names its flag by its index here.
    pub fn flags(&self) -> &[MirPlace] {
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

/// The end of one value at a scope exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirValueEnd {
    place: MirPlace,
    flag: Option<usize>,
    complete: bool,
}

impl MirValueEnd {
    /// Creates the end of the value in `place`. A flagged value ends only where its drop flag says it holds one.
    /// A complete value's finalizer step has nothing to do, so only its destruction runs.
    pub const fn new(place: MirPlace, flag: Option<usize>, complete: bool) -> Self {
        Self { place, flag, complete }
    }

    /// Returns the place whose value ends.
    pub const fn place(&self) -> &MirPlace {
        &self.place
    }

    /// Returns the index of the drop flag that decides the end at run time, if any.
    pub const fn flag(&self) -> Option<usize> {
        self.flag
    }

    /// Returns whether the value's finalizer step is already complete.
    pub const fn complete(&self) -> bool {
        self.complete
    }
}
