//! Why the calls among declarations that call each other end.

mod model;
mod search;

pub use model::{CallSizes, CalledWith, InputSize, RecursiveCall, input_sizes};
pub(super) use model::{SizeChange, SizeKind};
pub use search::endless_call;
