use std::io::{self, Write};

use bray_diagnostics::DiagnosticProjectCommandFailure;
use bray_messages::{
    DiagnosticLocale, DiagnosticRenderer, LanguageServerDocumentNotification, LanguageServerMessage,
    LanguageServerMessageRenderer,
};
use bray_project::{PACKAGE_MANIFEST_FILE_NAME, WORKSPACE_MANIFEST_FILE_NAME};
use bray_tooling::MessageCatalogSelection;
use serde_json::{Value, json};

use crate::model::InitializeParams;
use crate::protocol::{write_notification, write_request};
use crate::workspace::WorkspaceError;

const SHOW_MESSAGE: &str = "window/showMessage";
const LOG_MESSAGE: &str = "window/logMessage";

pub(super) struct ClientConfiguration {
    messages: MessageCatalogSelection,
    /// Renders the diagnostics of queries.
    pub(super) diagnostics: DiagnosticRenderer,
    pub(super) renderer: LanguageServerMessageRenderer,
    pub(super) multiline_semantic_tokens: bool,
    /// Whether the client lets the server register the project files it watches.
    pub(super) registers_watched_files: bool,
}

impl ClientConfiguration {
    /// Creates the configuration that applies until the client initializes the server.
    ///
    /// `messages` holds the locales that the server was started with.
    pub(super) const fn new(messages: MessageCatalogSelection) -> Self {
        Self {
            messages,
            diagnostics: DiagnosticRenderer::english(),
            renderer: LanguageServerMessageRenderer::english(),
            multiline_semantic_tokens: false,
            registers_watched_files: false,
        }
    }

    /// Applies the capabilities and the locale of the client.
    ///
    /// The client's locale follows the locales that the server was started with. One that is not a BCP 47 tag names no
    /// language, so it has no effect.
    ///
    /// # Errors
    ///
    /// Returns an error when the message bundle is broken. Diagnostics then stay in English and the server can continue.
    pub(super) fn initialize(&mut self, params: &InitializeParams) -> Result<(), DiagnosticProjectCommandFailure> {
        self.multiline_semantic_tokens = params
            .capabilities
            .text_document
            .as_ref()
            .and_then(|capabilities| capabilities.semantic_tokens)
            .is_some_and(|capabilities| capabilities.multiline_token_support);

        self.registers_watched_files = params
            .capabilities
            .workspace
            .and_then(|capabilities| capabilities.did_change_watched_files)
            .is_some_and(|capabilities| capabilities.dynamic_registration);

        // The clone keeps the locales that the server was started with apart from this client's locale.
        let messages = self.messages.clone();

        let messages = match params.locale.as_deref().and_then(DiagnosticLocale::try_new) {
            Some(locale) => messages.with_locale(locale),
            None => messages,
        };

        self.diagnostics = messages.renderer()?;

        Ok(())
    }
}

pub(super) fn log_invalid_notification(
    output: &mut dyn Write,
    notification: LanguageServerDocumentNotification,
    error: &serde_json::Error,
    renderer: LanguageServerMessageRenderer,
) -> io::Result<()> {
    let problem = bray_diagnostics::DiagnosticDocumentParseKind::from(error.classify());

    write_notification(
        output,
        LOG_MESSAGE,
        json!({
            "type": 1,
            "message": renderer.invalid_notification_params(notification, problem),
        }),
    )
}

/// Shows a workspace error to the user and writes its structured cause to the client log.
pub(super) fn publish_workspace_error(
    output: &mut dyn Write,
    error: &WorkspaceError,
    renderer: LanguageServerMessageRenderer,
) -> io::Result<()> {
    show_error(output, error.message(), renderer)?;

    log_failure(output, error.message(), &error.data(), renderer)
}

/// Warns the user that diagnostics stay in English because the message bundle is broken.
pub(super) fn warn_translations_unavailable(
    output: &mut dyn Write,
    failure: &DiagnosticProjectCommandFailure,
    renderer: LanguageServerMessageRenderer,
) -> io::Result<()> {
    write_notification(
        output,
        SHOW_MESSAGE,
        json!({
            "type": 2,
            "message": renderer.translations_unavailable(failure),
        }),
    )
}

/// Writes a failure and its structured cause to the client log.
pub(super) fn log_failure(
    output: &mut dyn Write,
    message: LanguageServerMessage,
    cause: &Value,
    renderer: LanguageServerMessageRenderer,
) -> io::Result<()> {
    write_notification(
        output,
        LOG_MESSAGE,
        json!({
            "type": 1,
            "message": renderer.failure_with_cause(message, &cause.to_string()),
        }),
    )
}

pub(super) fn show_error(
    output: &mut dyn Write,
    message: LanguageServerMessage,
    renderer: LanguageServerMessageRenderer,
) -> io::Result<()> {
    write_notification(
        output,
        SHOW_MESSAGE,
        json!({
            "type": 1,
            "message": renderer.render(message),
        }),
    )
}

/// Asks the client to report changes to project manifests and Bray sources.
pub(super) fn register_watched_files(output: &mut dyn Write) -> io::Result<()> {
    write_request(
        output,
        "bray-watched-files",
        "client/registerCapability",
        json!({
            "registrations": [{
                "id": "bray-watched-files",
                "method": "workspace/didChangeWatchedFiles",
                "registerOptions": {
                    "watchers": [
                        { "globPattern": format!("**/{WORKSPACE_MANIFEST_FILE_NAME}") },
                        { "globPattern": format!("**/{PACKAGE_MANIFEST_FILE_NAME}") },
                        { "globPattern": "**/*.bray" },
                    ],
                },
            }],
        }),
    )
}

pub(super) fn initialize_result() -> Value {
    json!({
        "capabilities": {
            "textDocumentSync": {
                "openClose": true,
                "change": 2,
            },
            "diagnosticProvider": {
                "interFileDependencies": true,
                "workspaceDiagnostics": false,
            },
            "hoverProvider": true,
            "definitionProvider": true,
            "referencesProvider": true,
            "completionProvider": {
                "resolveProvider": true,
                "triggerCharacters": [".", ":"],
            },
            "codeActionProvider": true,
            "signatureHelpProvider": {
                "triggerCharacters": ["(", ","],
            },
            "documentSymbolProvider": true,
            "semanticTokensProvider": {
                "legend": {
                    "tokenTypes": [
                        "namespace",
                        "type",
                        "class",
                        "enum",
                        "interface",
                        "struct",
                        "typeParameter",
                        "parameter",
                        "variable",
                        "property",
                        "enumMember",
                        "function",
                        "method",
                        "keyword",
                        "modifier",
                        "comment",
                        "string",
                        "number",
                        "operator"
                    ],
                    "tokenModifiers": [],
                },
                "full": true,
            },
        },
        "serverInfo": {
            "name": "Bray language server",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::publish_workspace_error;
    use crate::protocol::read_message;
    use crate::workspace::WorkspaceError;

    #[test]
    fn workspace_errors_are_shown_and_logged_with_their_cause() {
        let mut output = Vec::new();

        publish_workspace_error(
            &mut output,
            &WorkspaceError::DocumentNotFound,
            bray_messages::LanguageServerMessageRenderer::english(),
        )
        .expect("in-memory messages are written");

        let mut output = output.as_slice();
        let mut messages = Vec::new();

        while let Some(message) = read_message(&mut output).expect("the messages are framed") {
            messages.push(message);
        }

        assert_eq!(
            messages,
            [
                json!({
                    "jsonrpc": "2.0",
                    "method": "window/showMessage",
                    "params": { "type": 1, "message": "The requested document is not open." },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "method": "window/logMessage",
                    "params": {
                        "type": 1,
                        "message": r#"The requested document is not open. Cause: {"reason":"document_not_found"}"#,
                    },
                }),
            ]
        );
    }

    #[test]
    fn undecodable_document_notifications_are_logged_with_their_cause() {
        let error = serde_json::from_value::<crate::model::DidOpenParams>(json!({}))
            .expect_err("a didOpen notification without a document must not decode");

        let mut output = Vec::new();

        super::log_invalid_notification(
            &mut output,
            bray_messages::LanguageServerDocumentNotification::DidOpen,
            &error,
            bray_messages::LanguageServerMessageRenderer::english(),
        )
        .expect("an in-memory log message is written");

        let message = read_message(&mut output.as_slice())
            .expect("the log message is framed")
            .expect("one log message is written");

        assert_eq!(message["method"], "window/logMessage");
        assert_eq!(message["params"]["type"], 1);

        assert_eq!(
            message["params"]["message"],
            "The language client sent invalid parameters for textDocument/didOpen: found a value that does not match \
             the required schema."
        );
    }
}
