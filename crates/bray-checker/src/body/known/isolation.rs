//! What a body knows about storage that nothing may point into.

mod calls;
mod evidence;
mod promises;
mod raw;
mod storage;

pub use calls::UnprovenIsolation;
