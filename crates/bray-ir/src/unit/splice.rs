mod call;
mod cleanup;
mod mapping;

pub use call::{MirInlineParameters, inline_call, merge_awaited_call};
pub use cleanup::append_cleanup_continuation;
