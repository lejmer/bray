//! Why the calls among declarations that call each other end.

mod model;
mod search;

pub use model::{CallSizes, CalledWith, InputChanges, InputSize, RecursiveCall, RemainingFunction, input_sizes};
pub(super) use model::{InputNumber, InputPart, NumberValue};
pub use search::endless_call;
