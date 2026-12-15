mod completion;
mod diagnostics;
mod documentation;
mod keyword;
mod lookup;
mod position;
mod references;
mod semantic;

#[cfg(test)]
mod tests;

pub use completion::CompletionCandidate;
pub use lookup::SemanticAvailability;
pub(super) use lookup::declaration_for_syntax;
pub use position::CompletionPosition;
pub(super) use references::SourceReferenceIndex;
