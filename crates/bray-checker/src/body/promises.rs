//! What in a body could break the execution promises of its own declaration.

mod endings;
mod model;
mod reach;
mod scan;

pub use endings::EndingRule;
pub use model::{
    Breach, BrokenPromise, CalledCode, EndingGuard, EndingPromise, ExecutionPromise, PermittedChanges, PromisedEntries,
    ValueEnding,
};
pub(super) use model::{Cycle, Excuse};
pub(super) use reach::remaining_cycles;
pub use scan::PromiseScan;
pub(super) use scan::selects_element;
