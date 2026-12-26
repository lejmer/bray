mod control;
mod entry;
mod frame;
mod values;

pub use entry::{MirInlineParameters, inline_call};
pub use frame::merge_awaited_call;
