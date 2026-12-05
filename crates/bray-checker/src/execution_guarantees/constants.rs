use std::collections::BTreeSet;
use std::sync::Mutex;

use bray_symbols::{ConstantValueId, ConstantValueKind, SemanticValueStore};

use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// Calls of `const` functions with constant arguments, such as `size_of<u8>()`.
#[derive(Debug, Default)]
pub struct ConstantCalls {
    pub(crate) results: Vec<ExecutionCondition>,
    found: Mutex<BTreeSet<ExecutionCondition>>,
}

impl ConstantCalls {
    /// Uses conditions such as `size_of<u8>() == 1`.
    pub fn new(results: Vec<ExecutionCondition>) -> Self { Self { results, found: Mutex::default() } }

    /// Returns the calls that proofs came across.
    pub fn found(&self) -> BTreeSet<ExecutionCondition> { self.found.lock().expect(POISONED).clone() }

    pub(crate) fn extend(&self, calls: Vec<ExecutionCondition>) {
        if !calls.is_empty() { self.found.lock().expect(POISONED).extend(calls); }
    }
}

const POISONED: &str = "no thread panics while it notes a call";

impl ExecutionCondition {
    /// Returns the condition that a call has this result. There is none for types whose equal values can differ.
    pub fn constant_result(self, values: &SemanticValueStore, result: ConstantValueId) -> Option<Self> {
        match values.constant_value_data(result).kind() {
            ConstantValueKind::Boolean(true) => Some(self),
            ConstantValueKind::Boolean(false) => Some(Self::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![self])),
            ConstantValueKind::Integer(_) | ConstantValueKind::Character(_) | ConstantValueKind::String(_) => {
                let result = Self::new(K::Literal(values.shared_constant_value_data(result)));

                Some(Self::operation(bray_bound_tree::BoundOperator::Equal, vec![self, result]))
            }
            _ => None,
        }
    }
}
