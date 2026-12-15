use crate::DiagnosticLocale;
use crate::catalog::MessageCatalog;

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
}

/// A document notification whose parameters the language server decodes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LanguageServerDocumentNotification {
    /// `textDocument/didOpen`.
    DidOpen,
    /// `textDocument/didChange`.
    DidChange,
    /// `textDocument/didClose`.
    DidClose,
}

impl LanguageServerDocumentNotification {
    /// Returns the protocol method name.
    pub const fn method(self) -> &'static str {
        match self {
            Self::DidOpen => "textDocument/didOpen",
            Self::DidChange => "textDocument/didChange",
            Self::DidClose => "textDocument/didClose",
        }
    }
}

/// Locale-aware renderer for language-server protocol messages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LanguageServerMessageRenderer {
    catalog: MessageCatalog,
}

impl LanguageServerMessageRenderer {
    /// Creates a renderer for the selected locale.
    pub const fn new(locale: DiagnosticLocale) -> Self {
        Self { catalog: MessageCatalog::new(locale) }
    }

    /// Creates an English renderer.
    pub const fn english() -> Self {
        Self::new(DiagnosticLocale::English)
    }

    /// Renders one structured language-server message.
    pub fn render(self, message: LanguageServerMessage) -> &'static str {
        self.catalog.language_server_message(message)
    }

    /// Renders the log message for a document notification whose parameters do not decode.
    pub fn invalid_notification_params(
        self,
        notification: LanguageServerDocumentNotification,
        problem: bray_diagnostics::DiagnosticDocumentParseKind,
    ) -> String {
        self.catalog.language_server_invalid_notification_params(notification, problem)
    }
}

#[cfg(test)]
mod tests {
    use super::{LanguageServerMessage, LanguageServerMessageRenderer};

    #[test]
    fn protocol_messages_render_through_the_selected_catalog() {
        assert_eq!(
            LanguageServerMessageRenderer::english().render(LanguageServerMessage::ContentModified),
            "The document changed before the request completed."
        );
    }
}
