//! What the declarations of a body and of its calls say about the inputs they get.

mod callable;
mod equal_types;
mod parts;
mod stored;

pub(super) use callable::{Callee, called_value};
pub(super) use stored::raw_pointer_target;
