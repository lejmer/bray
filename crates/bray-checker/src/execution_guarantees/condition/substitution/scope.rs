use std::collections::BTreeMap;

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
    let mut roots = maps
        .into_iter()
        .flatten()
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
    pub(crate) fn new(
        values: &'a BTreeMap<ExecutionCondition, ExecutionCondition>,
        owners: &'a BTreeMap<ExecutionCondition, ExecutionCondition>,
    ) -> Self {
        Self {
            values: RewriteMap::new(values),
            owners: RewriteMap::new(owners),
            changing: changing_roots([values, owners]),
            mapped: RewriteMemo::default(),
        }
    }

    pub(crate) fn value(&self, value: &ExecutionCondition) -> ExecutionCondition {
        if self.preserves(value) {
            debug_assert_eq!(
                &self.rewrite(&RewriteMemo::default()).value(value),
                value,
                "a condition without a changing root rewrites to itself"
            );

            return value.clone();
        }

        if !value.fits(ExecutionCondition::WORK_LIMIT) {
            return ExecutionCondition::unknown();
        }

        self.rewrite(&self.mapped).value(value)
    }

    fn rewrite<'b>(&'b self, memo: &'b RewriteMemo) -> EqualityRewrite<'b> {
        EqualityRewrite {
            values: self.values,
            owners: Some(self.owners),
            memo,
        }
    }

    /// Whether the rewrite returns this condition unchanged. A changing entry can
    /// occur only inside a condition that has all of its root bits.
    fn preserves(&self, value: &ExecutionCondition) -> bool {
        !self.changing.iter().any(|roots| value.may_contain_all(*roots))
            && !(self.mapped.rebind_frames && value.contains_deferred())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use bray_symbols::SymbolOrdinal;

    use super::ExecutionSubstitution;
    use crate::{ExecutionCondition, ValueName};

    #[test]
    fn rewriting_an_aggregate_base_retains_unchanged_fields() {
        use crate::ExecutionConditionKind::{Constructed, Input};

        let base = ExecutionCondition::new(Input(ValueName::argument(SymbolOrdinal::new(0))));
        let renamed = ExecutionCondition::new(Input(ValueName::argument(SymbolOrdinal::new(1))));
        let projection = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let source_field = base.clone().project(projection);
        let reached_field = renamed.clone().project(projection);

        let original =
            ExecutionCondition::constructed(base.clone(), [(projection, ExecutionCondition::boolean(true))].into());

        let values = BTreeMap::from([
            (base, renamed.clone()),
            (reached_field.clone(), ExecutionCondition::boolean(false)),
        ]);

        let owners = BTreeMap::new();
        let substitution = ExecutionSubstitution::new(&values, &owners);
        let rewritten = substitution.value(&original);

        let (Constructed(_, original_fields), Constructed(actual, rewritten_fields)) =
            (original.kind(), rewritten.kind())
        else {
            panic!("renaming the base preserves the explicit tuple field");
        };

        assert_eq!(actual.as_ref(), &renamed);
        assert!(Arc::ptr_eq(original_fields, rewritten_fields));

        assert_eq!(
            substitution.value(&source_field),
            reached_field,
            "a reached field is not a second input to the join"
        );
    }
}
