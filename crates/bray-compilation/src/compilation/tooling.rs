mod completion;
mod diagnostics;
mod lookup;
mod references;
mod semantic;

#[cfg(test)]
mod tests;

pub use completion::CompletionCandidate;
pub use lookup::SemanticAvailability;
pub(super) use lookup::declaration_for_syntax;
pub(super) use references::SourceReferenceIndex;
