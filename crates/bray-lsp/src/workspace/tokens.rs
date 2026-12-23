use std::sync::{Arc, Mutex, PoisonError};

use super::CompilationRevision;

/// The semantic tokens last computed for one open document.
///
/// Every snapshot of the document shares them, so a request can reuse the tokens of its own version and can name what
/// changed since an earlier one.
#[derive(Debug, Default)]
pub(crate) struct DocumentTokens {
    last: Mutex<Option<Arc<VersionTokens>>>,
}

/// The encoded semantic tokens of one version of a document.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct VersionTokens {
    pub(crate) revision: CompilationRevision,
    pub(crate) data: Vec<u32>,
}

impl DocumentTokens {
    pub(crate) fn last(&self) -> Option<Arc<VersionTokens>> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(Arc::clone)
    }

    /// Keeps `tokens` unless a request for a later version already finished.
    pub(crate) fn keep(&self, tokens: &Arc<VersionTokens>) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);

        if last
            .as_ref()
            .is_none_or(|last| last.revision.generation <= tokens.revision.generation)
        {
            *last = Some(Arc::clone(tokens));
        }
    }
}

impl VersionTokens {
    /// Names these tokens in the protocol. Generations are unique in the workspace.
    pub(crate) fn result_id(&self) -> String {
        self.revision.generation.to_string()
    }
}
