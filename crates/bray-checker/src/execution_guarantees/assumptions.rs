use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use super::ExecutionCondition;

type Fact = (ExecutionCondition, bool);

/// The facts of one snapshot.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::execution_guarantees) struct AssumedFacts {
    premises: BTreeSet<Fact>,
    /// What the size limit adds to trusted evidence. These facts hold wherever their evidence does, so proofs use
    /// them, but they are no premises of a path and no outcome needs them as a guard.
    bounds: BTreeSet<Fact>,
}

impl AssumedFacts {
    fn is_empty(&self) -> bool {
        self.premises.is_empty() && self.bounds.is_empty()
    }
}

/// Shared evidence snapshots detach only when their established conditions change.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ExecutionAssumptions(Arc<AssumedFacts>);

impl Default for ExecutionAssumptions {
    fn default() -> Self {
        static EMPTY: LazyLock<Arc<AssumedFacts>> = LazyLock::new(Arc::default);

        Self(Arc::clone(&EMPTY))
    }
}

/// Reading the assumptions reads their premises.
impl std::ops::Deref for ExecutionAssumptions {
    type Target = BTreeSet<Fact>;

    fn deref(&self) -> &Self::Target {
        &self.0.premises
    }
}

impl ExecutionAssumptions {
    pub(in crate::execution_guarantees) fn snapshot(&self) -> &Arc<AssumedFacts> {
        &self.0
    }

    /// What the size limit adds to trusted evidence.
    pub(crate) fn bounds(&self) -> &BTreeSet<Fact> {
        &self.0.bounds
    }

    #[cfg(test)]
    pub(crate) fn shares_storage(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn insert(&mut self, condition: Fact) -> bool {
        if let Some(facts) = Arc::get_mut(&mut self.0) {
            return facts.premises.insert(condition);
        }

        if self.0.premises.contains(&condition) {
            return false;
        }

        Arc::make_mut(&mut self.0).premises.insert(condition)
    }

    /// Adds a bound that the size limit puts on trusted evidence.
    pub(crate) fn insert_bound(&mut self, bound: ExecutionCondition) {
        let bound = (bound, true);

        if !self.0.bounds.contains(&bound) {
            Arc::make_mut(&mut self.0).bounds.insert(bound);
        }
    }

    /// Extends a proof context without copying an already sufficient snapshot.
    pub(crate) fn joined_with<'a>(&'a self, other: &'a Self) -> Cow<'a, Self> {
        let covers = |wider: &Self, narrower: &Self| {
            narrower.0.premises.is_subset(&wider.0.premises) && narrower.0.bounds.is_subset(&wider.0.bounds)
        };

        if Arc::ptr_eq(&self.0, &other.0) || covers(self, other) {
            return Cow::Borrowed(self);
        }

        if covers(other, self) {
            return Cow::Borrowed(other);
        }

        Cow::Owned(Self(Arc::new(AssumedFacts {
            premises: self.0.premises.union(&other.0.premises).cloned().collect(),
            bounds: self.0.bounds.union(&other.0.bounds).cloned().collect(),
        })))
    }

    /// Keeps the facts that `keep` accepts. A bound goes with the other facts about its values.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Fact) -> bool) {
        if let Some(facts) = Arc::get_mut(&mut self.0) {
            facts.premises.retain(&mut keep);
            facts.bounds.retain(&mut keep);

            return;
        }

        // Evaluate each predicate once and retain snapshot identity when nothing changes.
        let removed = [&self.0.premises, &self.0.bounds]
            .map(|facts| facts.iter().filter(|fact| !keep(fact)).cloned().collect::<Vec<_>>());

        if removed.iter().all(Vec::is_empty) {
            return;
        }

        let facts = Arc::make_mut(&mut self.0);

        let [premises, bounds] = removed;

        for fact in premises {
            facts.premises.remove(&fact);
        }

        for fact in bounds {
            facts.bounds.remove(&fact);
        }

        if facts.is_empty() {
            *self = Self::default();
        }
    }
}

impl ExecutionAssumptions {
    /// Renames every fact as if each renamed fact were assumed into an empty set.
    /// A fact whose condition keeps its name and establishes only itself stays,
    /// so a rename that changes no fact keeps the snapshot.
    pub(crate) fn rename(&mut self, rename: impl Fn(&ExecutionCondition) -> ExecutionCondition) {
        let moved = [&self.0.premises, &self.0.bounds].map(|facts| {
            facts
                .iter()
                .filter_map(|(condition, holds)| {
                    let mut renamed = (rename(condition), *holds);

                    // A fact keeps what its other parts say when the rename forgets one of them.
                    if renamed.0.contains_unknown() && !condition.contains_unknown() {
                        renamed = (
                            condition.boolean_consequence(*holds, &mut |atom| {
                                Some(rename(atom)).filter(|atom| !atom.contains_unknown())
                            }),
                            true,
                        );
                    }

                    (renamed.0 != *condition || !condition.assumes_only_itself(*holds))
                        .then(|| ((condition.clone(), *holds), renamed))
                })
                .collect::<Vec<_>>()
        });

        if moved.iter().all(Vec::is_empty) {
            return;
        }

        let facts = Arc::make_mut(&mut self.0);

        for (moved, facts) in moved.into_iter().zip([&mut facts.premises, &mut facts.bounds]) {
            for (fact, _) in &moved {
                facts.remove(fact);
            }

            for (_, (renamed, holds)) in moved {
                renamed.assume(holds, facts);
            }
        }

        if facts.is_empty() {
            *self = Self::default();
        }
    }

    /// Maps the condition of every fact. A bound stays a bound.
    pub(crate) fn try_map<E>(
        &self,
        map: &mut impl FnMut(&ExecutionCondition) -> Result<ExecutionCondition, E>,
    ) -> Result<Self, E> {
        let mut mapped = |facts: &BTreeSet<Fact>| {
            facts
                .iter()
                .map(|(condition, holds)| Ok((map(condition)?, *holds)))
                .collect::<Result<BTreeSet<_>, E>>()
        };

        let facts = AssumedFacts {
            premises: mapped(&self.0.premises)?,
            bounds: mapped(&self.0.bounds)?,
        };

        Ok(if facts.is_empty() {
            Self::default()
        } else {
            Self(Arc::new(facts))
        })
    }

    /// Keeps only facts that the other snapshot also holds and reports whether any changed. A fact stays a bound only
    /// where both snapshots have it as one. A premise on either side stays a premise, so its guard stays too.
    pub(crate) fn intersect_with(&mut self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return false;
        }

        let holds = |facts: &AssumedFacts, fact: &Fact| facts.premises.contains(fact) || facts.bounds.contains(fact);

        let joined = AssumedFacts {
            premises: self
                .0
                .premises
                .iter()
                .chain(&self.0.bounds)
                .chain(&other.0.premises)
                .filter(|fact| holds(&self.0, fact) && holds(&other.0, fact))
                .filter(|fact| self.0.premises.contains(*fact) || other.0.premises.contains(*fact))
                .cloned()
                .collect(),
            bounds: self.0.bounds.intersection(&other.0.bounds).cloned().collect(),
        };

        if joined == *self.0 {
            return false;
        }

        *self = if joined.is_empty() {
            Self::default()
        } else {
            Self(Arc::new(joined))
        };

        true
    }
}

impl Extend<(ExecutionCondition, bool)> for ExecutionAssumptions {
    fn extend<T: IntoIterator<Item = (ExecutionCondition, bool)>>(&mut self, conditions: T) {
        for condition in conditions {
            self.insert(condition);
        }
    }
}

impl From<BTreeSet<(ExecutionCondition, bool)>> for ExecutionAssumptions {
    fn from(conditions: BTreeSet<(ExecutionCondition, bool)>) -> Self {
        if conditions.is_empty() {
            Self::default()
        } else {
            Self(Arc::new(AssumedFacts { premises: conditions, bounds: BTreeSet::new() }))
        }
    }
}

impl<const N: usize> From<[(ExecutionCondition, bool); N]> for ExecutionAssumptions {
    fn from(conditions: [(ExecutionCondition, bool); N]) -> Self {
        BTreeSet::from(conditions).into()
    }
}

impl FromIterator<(ExecutionCondition, bool)> for ExecutionAssumptions {
    fn from_iter<T: IntoIterator<Item = (ExecutionCondition, bool)>>(conditions: T) -> Self {
        conditions.into_iter().collect::<BTreeSet<_>>().into()
    }
}

impl<'a> IntoIterator for &'a ExecutionAssumptions {
    type Item = &'a (ExecutionCondition, bool);
    type IntoIter = std::collections::btree_set::Iter<'a, (ExecutionCondition, bool)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.premises.iter()
    }
}

impl IntoIterator for ExecutionAssumptions {
    type Item = (ExecutionCondition, bool);
    type IntoIter = std::collections::btree_set::IntoIter<(ExecutionCondition, bool)>;

    fn into_iter(self) -> Self::IntoIter {
        // Consuming a shared snapshot owns its keys without mutating another reader.
        Arc::unwrap_or_clone(self.0).premises.into_iter()
    }
}
