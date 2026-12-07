use hashbrown::HashMap;
use std::cell::RefCell;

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

/// Captured immutable inputs establish the scope of each pure condition query.
pub(crate) fn memoize_condition<T: Clone>(
    query: impl Fn(&ExecutionCondition) -> T,
) -> impl Fn(&ExecutionCondition) -> T {
    let memo = RefCell::new(HashMap::<ExecutionCondition, T>::new());

    move |value| {
        if let Some(result) = memo.borrow().get(value) {
            return result.clone();
        }

        let result = query(value);

        memo.borrow_mut().insert(value.clone(), result.clone());

        result
    }
}
