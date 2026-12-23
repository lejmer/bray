mod completion;
mod diagnostics;
mod documentation;
mod identifiers;
mod keyword;
mod lookup;
mod position;
mod references;
mod semantic;

// rust-style: allow(separate-test-module, reason = "the tests run whole tooling queries that span position, lookup, completion and diagnostics together")
#[cfg(test)]
mod tests;

pub use completion::CompletionCandidate;
pub use identifiers::IdentifierMeaning;
pub use lookup::SemanticAvailability;
pub(super) use lookup::declaration_for_syntax;
pub use position::CompletionPosition;
pub(super) use references::SourceReferenceIndex;
