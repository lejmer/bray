//! What a body knows about storage that nothing may point into.

mod calls;
mod changes;
mod evidence;
mod promises;
mod storage;

pub use calls::UnprovenIsolation;
