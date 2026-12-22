use std::sync::{Arc, Mutex};

use hashbrown::HashMap;

use super::super::super::ExecutionCondition;
use super::super::types::ValueTypes;
use super::terms::Terms;

/// The levels of the names that a body gives the results of operations. A name counts as the operation whose result it
/// has. See "Levels" in `contract-reasoning.md`.
#[derive(Default)]
pub(in crate::execution_guarantees::solver) struct NameLevels(Mutex<HashMap<ExecutionCondition, usize>>);

impl NameLevels {
    pub(super) fn of(&self, name: &ExecutionCondition) -> usize {
        self.0.lock().expect(POISONED).get(name).copied().unwrap_or(0)
    }

    /// Records that a name has the result of a calculation. A name that has a different one on each path counts as the
    /// highest of them.
    pub(in crate::execution_guarantees::solver) fn add(
        self: &Arc<Self>,
        name: &ExecutionCondition,
        calculated: &ExecutionCondition,
        types: &ValueTypes,
    ) {
        let level = Terms::new(Arc::clone(self)).level(calculated, types);

        if level > 0 {
            let mut levels = self.0.lock().expect(POISONED);
            let known = levels.entry(name.computed_value().clone()).or_default();

            *known = level.max(*known);
        }
    }
}

const POISONED: &str = "no thread panics while it reads a level";
