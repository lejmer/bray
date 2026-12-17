use std::cell::OnceCell;
use std::collections::BTreeSet;

use super::ExecutionCondition;
use crate::execution_guarantees::solver::{FactGroups, Facts};

type Conditions = BTreeSet<(ExecutionCondition, bool)>;

/// What the facts of one state establish. Ordinary facts are no evidence for a trusted condition.
fn prepared_facts(trusted: &Conditions, ordinary: &Conditions) -> Facts {
    let ordinary = ordinary.iter().filter(|(condition, _)| !condition.contains_trusted());

    Facts::new(trusted.iter().chain(ordinary))
}

/// Decides conditions from the facts of one state.
pub(crate) struct ExecutionProof<'a> {
    trusted: &'a Conditions,
    ordinary: &'a Conditions,
    groups: FactGroups,
    prepared: OnceCell<Facts>,
}

impl<'a> ExecutionProof<'a> {
    pub(crate) fn new(trusted: &'a Conditions, ordinary: &'a Conditions) -> Self {
        Self {
            trusted,
            ordinary,
            groups: FactGroups::default(),
            prepared: OnceCell::new(),
        }
    }

    fn facts(&self) -> &Facts {
        self.prepared.get_or_init(|| prepared_facts(self.trusted, self.ordinary))
    }

    /// Whether the condition holds, or nothing when the facts don't say.
    pub(crate) fn decide(&self, condition: &ExecutionCondition) -> Option<bool> {
        match condition.kind() {
            super::ExecutionConditionKind::Boolean(value) => Some(*value),
            super::ExecutionConditionKind::Unknown => None,
            _ => self.facts().decide(condition, &self.groups),
        }
    }
}
