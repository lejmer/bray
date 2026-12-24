//! What in a body could break the execution promises of its own declaration.

mod constant;
mod endings;
mod model;
mod reach;
mod scan;

pub use endings::EndingRule;
pub use model::{
    Breach, BrokenPromise, CalledCode, EndingGuard, EndingPromise, ExecutionPromise, MissingElement, PromisedEffect,
    PromisedEntries, ValueEnding, limits_writes,
};
pub(super) use model::{Cycle, Excuse};
pub(super) use reach::{cycles_among, only_value, stepped_cursor, taken_routes};
pub use scan::PromiseScan;
pub(super) use scan::{selects, selects_element};
