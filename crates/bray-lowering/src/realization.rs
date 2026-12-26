mod body;
mod context;
mod inlining;
mod optimization;

pub use body::{
    complete_awaited_calls, directly_completing_body, join_moved_slots, resolve_empty_admissions, synchronous_body,
    with_frame_execution_requirements, with_waiting_owners,
};
pub use context::{ConcreteMirContext, InlineSignature, InlineSitePolicy, InliningContext};
pub use inlining::inline_concrete_mir;
pub use optimization::simplify_concrete_mir;
