//! What the declarations of a body and of its calls say about the inputs they get.

mod callable;
mod equal_types;
mod hidden;
mod parts;
mod statics;
mod stored;
mod values;

pub(super) use callable::{Callee, CalleeSource};
pub(super) use stored::raw_pointer_target;
pub(super) use values::called_value;
