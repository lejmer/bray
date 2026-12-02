//! Exposes checker work counts to tests in other crates.

use std::cell::Cell;

thread_local! {
    static CLEANUP_PARTS: Cell<usize> = const { Cell::new(0) };
}

/// Returns how many lifecycle cleanup parts storage flow and execution replay have run on this thread.
pub fn cleanup_parts() -> usize {
    CLEANUP_PARTS.get()
}

pub(crate) fn count_cleanup_part() {
    CLEANUP_PARTS.set(CLEANUP_PARTS.get() + 1);
}
