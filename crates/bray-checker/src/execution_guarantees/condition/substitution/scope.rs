use std::collections::BTreeMap;

use super::super::ExecutionCondition;
use super::super::memo::ConditionMemo;

/// The results of one rewrite.
#[derive(Default)]
pub(super) struct RewriteMemo {
    pub(super) values: ConditionMemo<ExecutionCondition>,
    pub(super) owners: ConditionMemo<ExecutionCondition>,
    pub(super) rebind_frames: bool,
}

/// Immutable replacement entries retain whether any mapping changes its input.
#[derive(Clone, Copy)]
pub(super) struct RewriteMap<'a> {
    pub(super) entries: &'a BTreeMap<ExecutionCondition, ExecutionCondition>,
    pub(super) changed: bool,
}

impl<'a> RewriteMap<'a> {
    pub(super) fn new(entries: &'a BTreeMap<ExecutionCondition, ExecutionCondition>) -> Self {
        Self { entries, changed: changes_any(entries.iter()) }
    }
}

/// An identity entry only stops descent into an unchanged value, so maps without
/// a changing entry rewrite every condition to itself.
pub(super) fn changes_any<'a>(
    mut entries: impl Iterator<Item = (&'a ExecutionCondition, &'a ExecutionCondition)>,
) -> bool {
    entries.any(|(before, after)| before != after)
}
