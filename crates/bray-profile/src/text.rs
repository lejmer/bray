use std::borrow::Cow;

use bray_diagnostics::DiagnosticSnippetSource;
use serde::{Deserialize, Serialize};

/// Text recorded in a compiler profile report.
///
/// Report decoding creates it, and so does the compiler from a typed domain value when it writes a
/// report. No string becomes report text directly.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ProfileText(Box<str>);

impl ProfileText {
    /// Records the spelling of a typed domain value.
    pub fn of(source: &(impl DiagnosticSnippetSource + ?Sized)) -> Self {
        Self(source.diagnostic_snippet().into())
    }

    /// Records a stable compiler-defined key.
    pub fn key(key: &'static str) -> Self {
        Self(key.into())
    }

    /// Copies text that a decoded report recorded in a plain string field.
    pub(crate) fn recorded(text: &str) -> Self {
        Self(text.into())
    }

    /// Returns the exact recorded text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl DiagnosticSnippetSource for ProfileText {
    fn diagnostic_snippet(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}
