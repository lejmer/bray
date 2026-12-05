use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use bray_symbols::{ConstantValueId, ConstantValueKind, SemanticValueStore};

use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// The results of `const` functions with constant arguments, such as `size_of<u8>()`.
#[derive(Debug, Default)]
pub struct ConstantCalls {
    results: BTreeMap<ExecutionCondition, Option<ExecutionCondition>>,
    missing: Mutex<BTreeSet<ExecutionCondition>>,
}

impl ConstantCalls {
    /// Adds the result of a call, or that it has none. Returns whether it has one that proofs can use.
    pub fn insert(&mut self, values: &SemanticValueStore, call: ExecutionCondition, result: Option<ConstantValueId>) -> bool {
        let result = result.and_then(|result| call.constant_result(values, result));
        let is_known = result.is_some();

        self.results.insert(call, result);

        is_known
    }

    /// Returns the calls that proofs needed without knowing their results.
    pub fn take_missing(&mut self) -> BTreeSet<ExecutionCondition> {
        std::mem::take(self.missing.get_mut().expect(POISONED))
    }

    /// The condition that a call has its result, such as `size_of<u8>() == 1`.
    pub(crate) fn result(&self, call: &ExecutionCondition) -> Option<&ExecutionCondition> {
        let result = self.results.get(call);

        if result.is_none() { self.missing.lock().expect(POISONED).insert(call.clone()); }

        result?.as_ref()
    }
}

const POISONED: &str = "no thread panics while it notes a call";

impl ExecutionCondition {
    /// There is no result for types whose equal values can differ.
    fn constant_result(&self, values: &SemanticValueStore, result: ConstantValueId) -> Option<Self> {
        match values.constant_value_data(result).kind() {
            ConstantValueKind::Boolean(true) => Some(self.clone()),
            ConstantValueKind::Boolean(false) =>
                Some(Self::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![self.clone()])),
            ConstantValueKind::Integer(_) | ConstantValueKind::Character(_) | ConstantValueKind::String(_) => {
                let result = Self::new(K::Literal(values.shared_constant_value_data(result)));

                Some(Self::operation(bray_bound_tree::BoundOperator::Equal, vec![self.clone(), result]))
            }
            _ => None,
        }
    }
}
