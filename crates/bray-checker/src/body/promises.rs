//! What in a body could break the execution promises of its own declaration.

mod endings;
mod model;
mod reach;
mod scan;

pub use endings::EndingRule;
pub(super) use model::Excuse;
pub use model::{
    Breach, BrokenPromise, CalledCode, EndingGuard, EndingPromise, ExecutionPromise, PromisedEntries, ValueEnding,
};
pub use scan::PromiseScan;
pub(super) use scan::selects_element;
