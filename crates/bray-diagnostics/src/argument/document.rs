use bray_base::{JsonDecodeFailure, JsonDecodeFailureKind};

use super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue};
use crate::{Diagnostic, DiagnosticNote, DiagnosticNoteKind};

impl DiagnosticArg {
    /// Creates a structured document parse-failure argument.
    pub const fn document_parse_kind(kind: DiagnosticDocumentParseKind) -> Self {
        Self::new(
            DiagnosticArgName::DocumentParseKind,
            DiagnosticArgValue::DocumentParseKind(kind),
        )
    }

    /// Creates a one-based document line number.
    pub const fn document_line(line: u64) -> Self {
        Self::new(DiagnosticArgName::DocumentLine, DiagnosticArgValue::Count(line))
    }

    /// Creates a one-based document column number.
    pub const fn document_column(column: u64) -> Self {
        Self::new(DiagnosticArgName::DocumentColumn, DiagnosticArgValue::Count(column))
    }
}

/// Locale-neutral structured document parse category.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticDocumentParseKind {
    /// Malformed document syntax.
    Syntax,
    /// Syntactically valid data does not match the required schema.
    Schema,
    /// The document ended before a value was complete.
    UnexpectedEnd,
    /// The parser's input stream failed.
    Input,
    /// A compiler-owned value could not be serialized.
    Serialization,
}

impl DiagnosticDocumentParseKind {
    /// Returns the stable machine key for this parse category.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Syntax => "syntax",
            Self::Schema => "schema",
            Self::UnexpectedEnd => "unexpected_end",
            Self::Input => "input",
            Self::Serialization => "serialization",
        }
    }
}

impl From<serde_json::error::Category> for DiagnosticDocumentParseKind {
    fn from(category: serde_json::error::Category) -> Self {
        match category {
            serde_json::error::Category::Io => Self::Input,
            serde_json::error::Category::Syntax => Self::Syntax,
            serde_json::error::Category::Data => Self::Schema,
            serde_json::error::Category::Eof => Self::UnexpectedEnd,
        }
    }
}

impl From<JsonDecodeFailureKind> for DiagnosticDocumentParseKind {
    fn from(kind: JsonDecodeFailureKind) -> Self {
        match kind {
            JsonDecodeFailureKind::Syntax => Self::Syntax,
            JsonDecodeFailureKind::Schema => Self::Schema,
            JsonDecodeFailureKind::UnexpectedEnd => Self::UnexpectedEnd,
            JsonDecodeFailureKind::Input => Self::Input,
        }
    }
}

impl Diagnostic {
    /// Adds the document location of a JSON decoding failure, when the decoder reported one.
    pub fn with_json_decode_location(self, failure: JsonDecodeFailure) -> Self {
        match failure.location() {
            Some((line, column)) => self.with_note(
                DiagnosticNote::new(DiagnosticNoteKind::DocumentFailureLocation)
                    .with_arg(DiagnosticArg::document_line(line))
                    .with_arg(DiagnosticArg::document_column(column)),
            ),
            None => self,
        }
    }
}
