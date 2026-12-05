mod body;
mod context;
mod inlining;
mod optimization;

pub use body::resolve_empty_admissions;
pub use context::{ConcreteMirContext, InlineSignature, InlineSitePolicy, InliningContext};
pub use inlining::inline_concrete_mir;
pub use optimization::simplify_concrete_mir;
