mod context;
mod optimization;

pub use context::{ConcreteMirContext, InlineSignature, InlineSitePolicy, InliningContext};
pub use optimization::simplify_concrete_mir;
