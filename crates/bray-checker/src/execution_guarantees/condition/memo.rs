use hashbrown::HashMap;

use super::ExecutionCondition;
use std::sync::Mutex;

pub(in crate::execution_guarantees) type ConditionMemo<T = bool> = Mutex<HashMap<ExecutionCondition, T>>;

pub(in crate::execution_guarantees) fn cached_condition<T: Clone>(
    memo: &ConditionMemo<T>,
    value: &ExecutionCondition,
    compute: impl FnOnce() -> T,
) -> T {
    if let Some(result) = memo.lock().expect("condition query memo lock is not poisoned").get(value) {
        return result.clone();
    }

    let result = compute();

    memo.lock()
        .expect("condition query memo lock is not poisoned")
        .insert(value.clone(), result.clone());

    result
}
