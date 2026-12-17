use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, Weak};

use super::ExecutionCondition;
use crate::execution_guarantees::ExecutionAssumptions;
use crate::execution_guarantees::assumptions::AssumedFacts;
use crate::execution_guarantees::solver::{FactGroups, Facts, ValueTypes};

type Conditions = BTreeSet<(ExecutionCondition, bool)>;

/// What the facts of one state establish. Ordinary facts are no evidence for a trusted condition.
fn prepared_facts(trusted: &Conditions, ordinary: &Conditions) -> Facts {
    let ordinary = ordinary.iter().filter(|(condition, _)| !condition.contains_trusted());

    Facts::new(trusted.iter().chain(ordinary))
}

type Snapshots = [Weak<AssumedFacts>; 2];

/// Prepared facts with the snapshots whose addresses identify them.
type RetainedFacts = (Snapshots, Arc<Facts>);

/// Everything that one analysis has proven so far.
#[derive(Default)]
pub(crate) struct ExecutionProofCache {
    groups: FactGroups,
    /// Prepared facts by the addresses of their snapshots. A weak reference keeps the address from being used again.
    facts: Mutex<HashMap<[usize; 2], RetainedFacts>>,
}

impl std::fmt::Debug for ExecutionProofCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ExecutionProofCache").finish_non_exhaustive()
    }
}

// Memoization is not part of semantic flow-state identity.
impl PartialEq for ExecutionProofCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ExecutionProofCache {}

impl ExecutionProofCache {
    pub(crate) fn proof<'a>(
        &'a self,
        trusted: &'a ExecutionAssumptions,
        ordinary: &'a ExecutionAssumptions,
    ) -> ExecutionProof<'a> {
        ExecutionProof {
            trusted,
            ordinary,
            cache: Some((self, trusted, ordinary)),
            groups: OnceCell::new(),
            prepared: OnceCell::new(),
        }
    }

    fn prepare(&self, trusted: &ExecutionAssumptions, ordinary: &ExecutionAssumptions) -> Arc<Facts> {
        let snapshots = [trusted, ordinary].map(ExecutionAssumptions::snapshot);
        let key = snapshots.map(|snapshot| Arc::as_ptr(snapshot).addr());
        let mut facts = self.facts.lock().expect("analysis proof cache lock is not poisoned");

        let (_, prepared) = facts
            .entry(key)
            .or_insert_with(|| (snapshots.map(Arc::downgrade), Arc::new(prepared_facts(trusted, ordinary))));

        Arc::clone(prepared)
    }
}

/// Decides conditions from the facts of one state.
pub(crate) struct ExecutionProof<'a> {
    trusted: &'a Conditions,
    ordinary: &'a Conditions,
    cache: Option<(&'a ExecutionProofCache, &'a ExecutionAssumptions, &'a ExecutionAssumptions)>,
    groups: OnceCell<FactGroups>,
    prepared: OnceCell<Arc<Facts>>,
}

impl<'a> ExecutionProof<'a> {
    pub(crate) fn new(trusted: &'a Conditions, ordinary: &'a Conditions) -> Self {
        Self {
            trusted,
            ordinary,
            cache: None,
            groups: OnceCell::new(),
            prepared: OnceCell::new(),
        }
    }

    pub(crate) fn with_types(
        trusted: &'a Conditions,
        ordinary: &'a ExecutionAssumptions,
        types: Arc<ValueTypes>,
    ) -> Self {
        Self {
            trusted,
            ordinary,
            cache: None,
            groups: FactGroups::new(types).into(),
            prepared: OnceCell::new(),
        }
    }

    fn groups(&self) -> &FactGroups {
        self.cache
            .map_or_else(|| self.groups.get_or_init(FactGroups::default), |(cache, _, _)| &cache.groups)
    }

    fn facts(&self) -> &Facts {
        self.prepared.get_or_init(|| match self.cache {
            Some((cache, trusted, ordinary)) => cache.prepare(trusted, ordinary),
            None => Arc::new(prepared_facts(self.trusted, self.ordinary)),
        })
    }

    /// Whether the condition holds, or nothing when the facts don't say.
    pub(crate) fn decide(&self, condition: &ExecutionCondition) -> Option<bool> {
        match condition.kind() {
            super::ExecutionConditionKind::Boolean(value) => Some(*value),
            super::ExecutionConditionKind::Unknown => None,
            _ => self.facts().decide(condition, self.groups()),
        }
    }

    pub(crate) fn proves(&self, condition: &ExecutionCondition) -> bool {
        self.decide(condition) == Some(true)
    }

    /// Whether a requirement holds. Code that can't run satisfies every requirement without trusted conditions.
    pub(crate) fn satisfies(&self, requirement: &ExecutionCondition) -> bool {
        self.proves(requirement) || !requirement.contains_trusted() && self.facts().contradict(self.groups())
    }
}
