use super::super::source::format_english_quoted_text;

pub(super) fn format_english_message_catalog_problem(
    problem: &bray_diagnostics::DiagnosticMessageCatalogProblem,
) -> String {
    use bray_diagnostics::DiagnosticMessageCatalogProblem as Problem;

    match problem {
        Problem::UnsupportedFormat { expected, actual } => {
            format!("it uses format {actual}, but this toolchain reads format {expected}")
        }
        Problem::MessageSetMismatch { expected, actual } => {
            format!("it translates message set {actual}, but this toolchain uses message set {expected}")
        }
        Problem::InvalidLocale(locale) => format!(
            "it lists locale {}, which is not a BCP 47 language tag",
            format_english_quoted_text(locale.bounded())
        ),
        Problem::NonCanonicalLocale { locale, canonical } => format!(
            "it lists locale {} instead of its canonical form {}",
            format_english_quoted_text(locale.bounded()),
            format_english_quoted_text(canonical.as_str())
        ),
        Problem::DuplicateLocale(locale) => {
            format!("locale {} already has messages", format_english_quoted_text(locale.as_str()))
        }
        Problem::MissingMessage(message) => {
            format!("it does not translate message {}", format_english_quoted_text(message.as_str()))
        }
        Problem::UnknownMessage(message) => format!(
            "it translates {}, which is not a message of this toolchain",
            format_english_quoted_text(message.bounded())
        ),
        Problem::DuplicateMessage(message) => format!(
            "it translates message {} more than once",
            format_english_quoted_text(message.as_str())
        ),
        Problem::EmptyTranslation(message) => format!(
            "its translation of message {} is empty",
            format_english_quoted_text(message.as_str())
        ),
        Problem::MissingArgument { message, argument } => format!(
            "its translation of message {} leaves out argument {}",
            format_english_quoted_text(message.as_str()),
            format_english_quoted_text(argument.as_str())
        ),
        Problem::UnknownArgument { message, argument } => format!(
            "its translation of message {} uses argument {}, which the message does not have",
            format_english_quoted_text(message.as_str()),
            format_english_quoted_text(argument.bounded())
        ),
    }
}
