use std::sync::{Arc, Mutex};

use bray_symbols::{ConstantValueData, ConstantValueKind};
use hashbrown::HashMap;

use crate::{ExecutionCondition, ExecutionConditionKind as K};

type Evaluate = dyn Fn(&ExecutionCondition) -> Option<Arc<ConstantValueData>> + Send + Sync;

/// Evaluates calls of `const` functions with constant arguments, such as `size_of<u8>()`, when a proof needs them.
#[derive(Default)]
pub struct ConstantCalls {
    evaluate: Option<Box<Evaluate>>,
    results: Mutex<HashMap<ExecutionCondition, Option<ExecutionCondition>>>,
}

impl ConstantCalls {
    /// `evaluate` returns the result of a call, or nothing when the call has none.
    pub fn new(evaluate: impl Fn(&ExecutionCondition) -> Option<Arc<ConstantValueData>> + Send + Sync + 'static) -> Self {
        Self { evaluate: Some(Box::new(evaluate)), results: Mutex::default() }
    }

    /// What a call with constant arguments returns, when the rules can use it.
    pub(crate) fn result(&self, call: &ExecutionCondition) -> Option<ExecutionCondition> {
        let evaluate = self.evaluate.as_ref().filter(|_| call.is_constant_call())?;

        if let Some(result) = self.results.lock().expect(POISONED).get(call) { return result.clone(); }

        // Other threads can evaluate the same call meanwhile. The evaluation is cached, so they get the same result.
        let result = evaluate(call).and_then(|result| match result.kind() {
            ConstantValueKind::Boolean(value) => Some(ExecutionCondition::boolean(*value)),
            // Equal values of other types can differ.
            ConstantValueKind::Integer(_) | ConstantValueKind::Character(_) | ConstantValueKind::String(_) =>
                Some(ExecutionCondition::new(K::Literal(result))),
            _ => None,
        });

        self.results.lock().expect(POISONED).insert(call.clone(), result.clone());

        result
    }
}

impl std::fmt::Debug for ConstantCalls {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ConstantCalls").field("results", &self.results).finish_non_exhaustive()
    }
}

const POISONED: &str = "no thread panics while it evaluates a call";
