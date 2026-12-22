use crate::catalog::english;

/// Structured user-facing messages emitted by the language-server protocol boundary.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LanguageServerMessage {
    /// Request parameters do not match the method contract.
    InvalidParams,
    /// The requested protocol method is not supported.
    MethodNotFound,
    /// The request was cancelled before completion.
    RequestCancelled,
    /// The compilation changed before the request completed.
    ContentModified,
    /// The language-server request could not produce a result.
    QueryFailed,
    /// The workspace compilation could not be created.
    CompilationFailed,
    /// The requested document is not open.
    DocumentNotFound,
    /// The document URI is invalid.
    InvalidDocumentUri,
    /// A document edit does not describe a valid source range.
    InvalidDocumentEdit,
    /// The document version is invalid or stale.
    InvalidDocumentVersion,
    /// The project does not contain the requested product.
    ProductNotFound,
    /// The source is too large to represent.
    SourceTooLarge,
    /// The selected target is not supported by the product or compiler.
    UnsupportedTarget,
    /// A live workspace dependency could not provide its interface.
    DependencyUnavailable,
    /// The compiler panicked while it answered a request or updated a document.
    CompilerPanicked,
    /// The project manifests could not be loaded again after they changed.
    ProjectLoadFailed,
}

/// A notification whose parameters the language server decodes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LanguageServerNotification {
    /// `$/cancelRequest`.
    CancelRequest,
    /// `textDocument/didOpen`.
    DidOpen,
    /// `textDocument/didChange`.
    DidChange,
    /// `textDocument/didClose`.
    DidClose,
    /// `workspace/didChangeWatchedFiles`.
    DidChangeWatchedFiles,
}

impl LanguageServerNotification {
    /// Returns the protocol method name.
    pub const fn method(self) -> &'static str {
        match self {
            Self::CancelRequest => "$/cancelRequest",
            Self::DidOpen => "textDocument/didOpen",
            Self::DidChange => "textDocument/didChange",
            Self::DidClose => "textDocument/didClose",
            Self::DidChangeWatchedFiles => "workspace/didChangeWatchedFiles",
        }
    }
}

/// Renderer for language-server protocol messages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LanguageServerMessageRenderer;

impl LanguageServerMessageRenderer {
    /// Creates an English renderer.
    pub const fn english() -> Self {
        Self
    }

    /// Renders one structured language-server message.
    pub fn render(self, message: LanguageServerMessage) -> &'static str {
        english::language_server_message(message)
    }

    /// Renders a failure message followed by its structured cause, for the client log.
    ///
    /// `structured_cause` is the machine-readable cause that the language server also reports in error data. It is
    /// shown as given and is not localized.
    pub fn failure_with_cause(self, message: LanguageServerMessage, structured_cause: &str) -> String {
        english::language_server_failure_with_cause(message, structured_cause)
    }

    /// Renders the warning that a broken bundle of translated messages leaves the language server in English.
    pub fn translations_unavailable(self, failure: &bray_diagnostics::DiagnosticProjectCommandFailure) -> String {
        english::language_server_translations_unavailable(failure)
    }

    /// Renders the log message for a notification whose parameters do not decode.
    pub fn invalid_notification_params(
        self,
        notification: LanguageServerNotification,
        problem: bray_diagnostics::DiagnosticDocumentParseKind,
    ) -> String {
        english::language_server_invalid_notification_params(notification, problem)
    }
}

#[cfg(test)]
mod tests {
    use super::{LanguageServerMessage, LanguageServerMessageRenderer};

    #[test]
    fn failures_render_with_their_structured_cause() {
        assert_eq!(
            LanguageServerMessageRenderer::english()
                .failure_with_cause(LanguageServerMessage::DocumentNotFound, r#"{"reason":"document_not_found"}"#),
            r#"The requested document is not open. Cause: {"reason":"document_not_found"}"#
        );
    }

    #[test]
    fn protocol_messages_render_through_the_selected_catalog() {
        assert_eq!(
            LanguageServerMessageRenderer::english().render(LanguageServerMessage::ContentModified),
            "The document changed before the request completed."
        );
    }
}
