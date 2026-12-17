use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use super::ExecutionCondition;

type Fact = (ExecutionCondition, bool);

/// The facts of one snapshot.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::execution_guarantees) struct AssumedFacts {
    premises: BTreeSet<Fact>,
}

impl AssumedFacts {
    fn is_empty(&self) -> bool {
        self.premises.is_empty()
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

    pub(crate) fn insert(&mut self, condition: Fact) -> bool {
        if let Some(facts) = Arc::get_mut(&mut self.0) {
            return facts.premises.insert(condition);
        }

        if self.0.premises.contains(&condition) {
            return false;
        }

        Arc::make_mut(&mut self.0).premises.insert(condition)
    }
}

impl ExecutionAssumptions {
    /// Maps the condition of every fact.
    pub(crate) fn try_map<E>(
        &self,
        map: &mut impl FnMut(&ExecutionCondition) -> Result<ExecutionCondition, E>,
    ) -> Result<Self, E> {
        let premises = self
            .0
            .premises
            .iter()
            .map(|(condition, holds)| Ok((map(condition)?, *holds)))
            .collect::<Result<_, E>>()?;

        let facts = AssumedFacts { premises };

        Ok(if facts.is_empty() {
            Self::default()
        } else {
            Self(Arc::new(facts))
        })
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
            Self(Arc::new(AssumedFacts { premises: conditions }))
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
