mod aggregate;
mod body;
mod boundary;
mod calls;
mod destruction;
mod expansion;
mod frame;
mod outcome;
mod outgoing;
mod representation;
mod slots;
mod storage;
mod task;

pub use body::lower_lifecycle;
pub use boundary::expand_boundary_owners;
pub use expansion::expand_lifecycle_continuations;
pub use frame::synchronous_resolution_waits;
