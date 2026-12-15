use std::io::{self, Write};

use bray_messages::{
    DiagnosticLocale, LanguageServerDocumentNotification, LanguageServerMessage, LanguageServerMessageRenderer,
};
use serde_json::{Value, json};

use crate::model::InitializeParams;
use crate::protocol::write_notification;
use crate::workspace::WorkspaceError;

const SHOW_MESSAGE: &str = "window/showMessage";
const LOG_MESSAGE: &str = "window/logMessage";

#[derive(Clone, Copy)]
pub(super) struct ClientConfiguration {
    pub(super) renderer: LanguageServerMessageRenderer,
    pub(super) multiline_semantic_tokens: bool,
}

impl Default for ClientConfiguration {
    fn default() -> Self {
        Self {
            renderer: LanguageServerMessageRenderer::english(),
            multiline_semantic_tokens: false,
        }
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

pub(super) fn publish_workspace_error(
    output: &mut dyn Write,
    error: WorkspaceError,
    renderer: LanguageServerMessageRenderer,
) -> io::Result<()> {
    show_error(output, error.message(), renderer)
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

pub(super) fn client_configuration(params: &InitializeParams) -> ClientConfiguration {
    let locale = match params.locale.as_deref() {
        Some(_) | None => DiagnosticLocale::English,
    };

    let multiline_semantic_tokens = params
        .capabilities
        .text_document
        .as_ref()
        .and_then(|capabilities| capabilities.semantic_tokens)
        .is_some_and(|capabilities| capabilities.multiline_token_support);

    ClientConfiguration {
        renderer: LanguageServerMessageRenderer::new(locale),
        multiline_semantic_tokens,
    }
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
                "resolveProvider": false,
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

    use crate::protocol::read_message;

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
