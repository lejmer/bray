//! What the declarations of a body and of its calls say about the inputs they get.

mod callable;
mod equal_types;
mod hidden;
mod isolated;
mod parts;
mod statics;
mod stored;
mod types;
mod values;

pub(super) use callable::{Callee, CalleeInputs, CalleeSource, input_position};
pub(super) use hidden::paired_parts;
pub(super) use stored::raw_pointer_target;
pub(super) use values::{called_value, indirect_callee, produced_by};
