use crate::LanguageServerMessage;

pub(crate) const fn message(message: LanguageServerMessage) -> &'static str {
    match message {
        LanguageServerMessage::InvalidParams => "Invalid request parameters.",
        LanguageServerMessage::MethodNotFound => "The requested method is not supported.",
        LanguageServerMessage::RequestCancelled => "The request was cancelled.",
        LanguageServerMessage::ContentModified => "The document changed before the request completed.",
        LanguageServerMessage::QueryFailed => "The language-server request could not be completed.",
        LanguageServerMessage::CompilationFailed => "The workspace compilation could not be created.",
        LanguageServerMessage::DocumentNotFound => "The requested document is not open.",
        LanguageServerMessage::InvalidDocumentUri => "The document URI is invalid.",
        LanguageServerMessage::InvalidDocumentEdit => "The document edit range is invalid.",
        LanguageServerMessage::InvalidDocumentVersion => "The document version is invalid or stale.",
        LanguageServerMessage::ProductNotFound => "The project does not contain the requested product.",
        LanguageServerMessage::SourceTooLarge => "The source is too large to represent.",
        LanguageServerMessage::UnsupportedTarget => "The selected target is not supported by this product or compiler.",
        LanguageServerMessage::DependencyUnavailable => {
            "A workspace dependency could not provide its compiled interface."
        }
        LanguageServerMessage::CompilerPanicked => "The compiler stopped on an internal error. This is a compiler bug.",
        LanguageServerMessage::ProjectLoadFailed => "The project could not be loaded after its manifests changed.",
    }
}

pub(crate) fn failure_with_cause(message: LanguageServerMessage, structured_cause: &str) -> String {
    format!("{} Cause: {structured_cause}", self::message(message))
}

pub(crate) fn translations_unavailable(failure: &bray_diagnostics::DiagnosticProjectCommandFailure) -> String {
    format!(
        "Messages are shown in English: {}.",
        super::argument::format_english_project_command_failure(failure)
    )
}

pub(crate) fn invalid_notification_params(
    notification: crate::LanguageServerDocumentNotification,
    problem: bray_diagnostics::DiagnosticDocumentParseKind,
) -> String {
    format!(
        "The language client sent invalid parameters for {}: found {}.",
        notification.method(),
        super::argument::format_english_document_parse_kind(problem)
    )
}
