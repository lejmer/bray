use std::collections::{BTreeMap, HashMap};

use super::super::ExecutionCondition;
use super::super::memo::ConditionMemo;
use super::rewriting::EqualityRewrite;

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

/// The root bits of each changing entry, without sets that contain another one.
/// A condition that contains a superset also contains the smaller set.
fn changing_roots(maps: [&BTreeMap<ExecutionCondition, ExecutionCondition>; 2]) -> Vec<u64> {
    let mut roots = maps.into_iter().flatten()
        .filter(|(before, after)| before != after)
        .map(|(before, _)| before.roots())
        .collect::<Vec<_>>();

    roots.sort_unstable_by_key(|roots| roots.count_ones());
    roots.dedup();

    let mut minimal = Vec::new();

    for candidate in roots {
        if !minimal.iter().any(|roots: &u64| roots & !candidate == 0) {
            minimal.push(candidate);
        }
    }

    minimal
}

/// Values that equal each other, with the one that stands for them.
#[derive(Default)]
pub(crate) struct EqualValues {
    entries: BTreeMap<ExecutionCondition, ExecutionCondition>,
    changing: Vec<u64>,
    rewritten: RewriteMemo,
}

impl EqualValues {
    pub(crate) fn new(entries: BTreeMap<ExecutionCondition, ExecutionCondition>) -> Self {
        Self { changing: changing_roots([&entries, &BTreeMap::new()]), entries, rewritten: RewriteMemo::default() }
    }

    pub(crate) fn entries(&self) -> &BTreeMap<ExecutionCondition, ExecutionCondition> { &self.entries }

    /// The condition with one value for all values that equal each other, or nothing when it doesn't change.
    pub(crate) fn rewrite(&self, condition: &ExecutionCondition) -> Option<ExecutionCondition> {
        if !self.changing.iter().any(|roots| condition.may_contain_all(*roots)) { return None; }

        let rewrite = EqualityRewrite {
            values: RewriteMap { entries: &self.entries, changed: true }, owners: None, memo: &self.rewritten,
        };

        Some(rewrite.value(condition)).filter(|rewritten| rewritten != condition)
    }
}

/// Reuse pure rewriting across one forest and one immutable pair of maps.
/// Structural identity can be shared with the body, while results stay within these maps.
///
/// Where paths meet, conditions can contain those of earlier paths. They would grow
/// with every path, so large ones that a map changes become unknown.
pub(crate) struct ExecutionSubstitution<'a> {
    values: RewriteMap<'a>,
    owners: RewriteMap<'a>,
    // The distinct root bits of entries that change their input.
    changing: Vec<u64>,
    mapped: RewriteMemo,
}

impl<'a> ExecutionSubstitution<'a> {
    pub(crate) fn new(values: &'a BTreeMap<ExecutionCondition, ExecutionCondition>, owners: &'a BTreeMap<ExecutionCondition, ExecutionCondition>) -> Self {
        Self {
            values: RewriteMap::new(values),
            owners: RewriteMap::new(owners),
            changing: changing_roots([values, owners]),
            mapped: RewriteMemo::default(),
        }
    }

    pub(crate) fn frame_inputs(values: &'a BTreeMap<ExecutionCondition, ExecutionCondition>, owners: &'a BTreeMap<ExecutionCondition, ExecutionCondition>) -> Self {
        let mut substitution = Self::new(values, owners);

        substitution.mapped.rebind_frames = true;

        substitution
    }

    pub(crate) fn has_changes(&self) -> bool { self.values.changed || self.owners.changed }

    pub(crate) fn is_empty(&self) -> bool { self.values.entries.is_empty() && self.owners.entries.is_empty() }

    pub(crate) fn value(&self, value: &ExecutionCondition) -> ExecutionCondition {
        if self.preserves(value) {
            debug_assert_eq!(&self.rewrite(&RewriteMemo::default()).value(value), value,
                "a condition without a changing root rewrites to itself");

            return value.clone();
        }

        if !value.fits(ExecutionCondition::WORK_LIMIT) { return ExecutionCondition::unknown(); }

        self.rewrite(&self.mapped).value(value)
    }

    pub(crate) fn owner(&self, value: &ExecutionCondition) -> ExecutionCondition {
        let owner = value.owner_identity();

        if self.preserves(owner) && owner.owner_identity() == owner {
            debug_assert_eq!(&self.rewrite(&RewriteMemo::default()).joined_owner(value), owner,
                "an owner without a changing root rewrites to itself");

            return owner.clone();
        }

        if !owner.fits(ExecutionCondition::WORK_LIMIT) { return ExecutionCondition::unknown(); }

        self.rewrite(&self.mapped).joined_owner(value)
    }

    fn rewrite<'b>(&'b self, memo: &'b RewriteMemo) -> EqualityRewrite<'b> {
        EqualityRewrite { values: self.values, owners: Some(self.owners), memo }
    }

    /// Whether the rewrite returns this condition unchanged. A changing entry can
    /// occur only inside a condition that has all of its root bits.
    fn preserves(&self, value: &ExecutionCondition) -> bool {
        !self.changing.iter().any(|roots| value.may_contain_all(*roots))
            && !(self.mapped.rebind_frames && value.contains_deferred())
    }
}

/// Capture a forest against one immutable predecessor map without expanding inserted snapshots.
pub(crate) struct SnapshotSubstitution<'a> {
    snapshots: RewriteMap<'a>,
    mapped: ConditionMemo<ExecutionCondition>,
}

impl<'a> SnapshotSubstitution<'a> {
    pub(crate) fn new(snapshots: &'a BTreeMap<ExecutionCondition, ExecutionCondition>) -> Self {
        Self { snapshots: RewriteMap::new(snapshots), mapped: ConditionMemo::default() }
    }

    pub(crate) fn apply(&self, condition: &ExecutionCondition) -> ExecutionCondition {
        if !self.snapshots.changed { return condition.clone(); }

        let replace = |value: &ExecutionCondition| super::rewriting::snapshot_value(value, self.snapshots.entries);

        condition.substitute_values(&replace, &self.mapped)
    }
}

/// Replaces the known guards of one state in any number of conditions.
pub(crate) struct GuardSubstitution {
    facts: HashMap<ExecutionCondition, ExecutionCondition>,
    mapped: ConditionMemo<ExecutionCondition>,
    changed: bool,
}

impl GuardSubstitution {
    pub(crate) fn new<'a>(
        replacements: impl IntoIterator<Item = (&'a ExecutionCondition, ExecutionCondition)>,
    ) -> Self {
        let mut facts = HashMap::new();

        for (condition, replacement) in replacements { facts.insert(condition.clone(), replacement); }

        let changed = changes_any(facts.iter());

        Self { facts, mapped: ConditionMemo::default(), changed }
    }

    pub(crate) fn apply(&self, condition: &ExecutionCondition) -> ExecutionCondition {
        if !self.changed { return condition.clone(); }

        let replace = |value: &ExecutionCondition| match value.kind() {
            crate::ExecutionConditionKind::Trusted(_) => Some(value.clone()),
            _ => self.facts.get(value).cloned(),
        };

        condition.substitute_values(&replace, &self.mapped)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use bray_bound_tree::BoundOperator::{LogicalAnd, LogicalOr};
    use bray_bound_tree::StorageProjection;
    use bray_symbols::SymbolOrdinal;

    use super::ExecutionSubstitution;
    use crate::{ExecutionCondition, ValueName};

    #[test]
    fn predecessor_projection_reads_the_captured_payload() {
        let result = ExecutionCondition::new(crate::ExecutionConditionKind::Result);

        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(
            ValueName::argument(SymbolOrdinal::new(0))));

        let payload = ExecutionCondition::new(crate::ExecutionConditionKind::Input(
            ValueName::argument(SymbolOrdinal::new(1))));

        let nullable = result.clone().project(StorageProjection::NullableValue);
        let selected = nullable.clone().project(StorageProjection::NullableValue);

        let source = ExecutionCondition::constructed(owner, [
            (bray_bound_tree::StorageProjection::NullableValue, payload.clone()),
        ].into());

        let snapshots = BTreeMap::from([(nullable, source)]);

        let substitution = super::SnapshotSubstitution::new(&snapshots);

        assert_eq!(substitution.apply(&selected).into_component_data(), payload);
        assert_eq!(substitution.apply(&selected.borrowed()), payload.borrowed());
    }

    #[test]
    fn snapshots_preserve_capture_boundaries() {
        let input = |index| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(index))));
        let owner = input(0);
        let inserted = ExecutionCondition::new(crate::ExecutionConditionKind::Borrowed(Arc::new(owner.clone())));
        let snapshots = BTreeMap::from([(owner.clone(), inserted.clone())]);
        let scope = super::SnapshotSubstitution::new(&snapshots);
        let captured = ExecutionCondition::new(crate::ExecutionConditionKind::Entry { condition: Arc::new(owner.clone()), captured: true });

        for _ in 0..2 {
            assert_eq!(scope.apply(&owner), inserted, "inserted snapshots are not recursively expanded");
            assert_eq!(scope.apply(&captured), captured, "captured entry contents remain opaque");
        }

        let changed = BTreeMap::from([(owner.clone(), input(1))]);
        let other = super::SnapshotSubstitution::new(&changed);

        assert_eq!(other.apply(&owner), input(1));
        assert_eq!(scope.apply(&owner), inserted, "another map cannot replace this scope's answers");
    }

    #[test]
    fn guard_rewriting_does_not_rewrite_qualified_atoms() {
        let input = |index| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(index))));
        let guard = input(0);
        let qualified = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(guard.clone())));
        let mut condition = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(LogicalOr, vec![guard.clone(), qualified.clone()].into()));

        for _ in 0..8 {
            condition = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(LogicalAnd, vec![condition.clone(), condition].into()));
        }

        let scope = super::GuardSubstitution::new([(&guard, ExecutionCondition::boolean(false))]);

        assert_eq!(scope.apply(&qualified), qualified);

        let replaced = super::GuardSubstitution::new([(&guard, ExecutionCondition::boolean(true))]);

        assert_eq!(scope.apply(&guard), ExecutionCondition::boolean(false));
        assert_eq!(replaced.apply(&guard), ExecutionCondition::boolean(true));

        let identity = super::GuardSubstitution::new([(&guard, ExecutionCondition::boolean(false)), (&guard, guard.clone())]);

        assert_eq!(identity.apply(&condition), condition, "the final mapping determines whether rewriting is necessary");
    }

    #[test]
    fn scoped_rewriting_reuses_roots_without_crossing_owner_or_map_boundaries() {
        let input = |index| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(index))));
        let values = BTreeMap::from([(input(0), input(4))]);
        let owners = BTreeMap::from([(input(0), input(2))]);
        let substitution = ExecutionSubstitution::new(&values, &owners);
        let claim = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(0))));

        assert_eq!(substitution.value(&input(0)), input(4));
        assert_eq!(substitution.owner(&input(0)), input(2));
        assert_eq!(substitution.value(&input(0)), input(4));

        let first = substitution.value(&claim);
        let second = substitution.value(&claim);

        let (crate::ExecutionConditionKind::Trusted(first), crate::ExecutionConditionKind::Trusted(second)) = (first.kind(), second.kind()) else {
            panic!("value substitution retains the occurrence qualifier");
        };

        assert_eq!(**first, input(4));
        assert!(Arc::ptr_eq(first, second), "the same root is rewritten once within its forest");

        let other_values = BTreeMap::from([(input(0), input(5))]);
        let other = ExecutionSubstitution::new(&other_values, &owners);

        assert_eq!(other.value(&input(0)), input(5));
        assert_eq!(other.owner(&input(0)), input(2));

        let mut repeated = claim;

        for index in 0..9 {
            repeated = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
                if index % 2 == 0 { LogicalAnd } else { LogicalOr },
                vec![repeated.clone(), repeated].into(),
            ));
        }

        let expected = repeated.with_joined_values(&values, &owners);

        for _ in 0..2 {
            assert_eq!(substitution.value(&repeated), expected, "a remembered rewrite gives the same result");
        }
    }

    #[test]
    fn rewriting_an_aggregate_base_retains_unchanged_fields() {
        use crate::ExecutionConditionKind::{Constructed, Input};

        let base = ExecutionCondition::new(Input(ValueName::argument(SymbolOrdinal::new(0))));
        let renamed = ExecutionCondition::new(Input(ValueName::argument(SymbolOrdinal::new(1))));
        let projection = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let source_field = base.clone().project(projection);
        let reached_field = renamed.clone().project(projection);
        let original = ExecutionCondition::constructed(base.clone(), [(projection, ExecutionCondition::boolean(true))].into());
        let values = BTreeMap::from([(base, renamed.clone()), (reached_field.clone(), ExecutionCondition::boolean(false))]);
        let owners = BTreeMap::new();
        let substitution = ExecutionSubstitution::new(&values, &owners);
        let rewritten = substitution.value(&original);

        let (Constructed(_, original_fields), Constructed(actual, rewritten_fields)) = (original.kind(), rewritten.kind()) else {
            panic!("renaming the base preserves the explicit tuple field");
        };

        assert_eq!(actual.as_ref(), &renamed);
        assert!(Arc::ptr_eq(original_fields, rewritten_fields));
        assert_eq!(substitution.value(&source_field), reached_field, "a reached field is not a second input to the join");
    }
}
