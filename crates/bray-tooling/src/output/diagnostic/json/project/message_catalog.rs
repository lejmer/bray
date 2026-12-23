use serde::Serialize;

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticMessageCatalogProblemJson {
    UnsupportedFormat {
        expected: u32,
        actual: u32,
    },
    MessageSetMismatch {
        expected: u32,
        actual: u32,
    },
    InvalidLocale {
        locale: String,
    },
    NonCanonicalLocale {
        locale: String,
        canonical: String,
    },
    DuplicateLocale {
        locale: String,
    },
    MissingMessage {
        message: String,
    },
    UnknownMessage {
        message: String,
    },
    DuplicateMessage {
        message: String,
    },
    EmptyTranslation {
        message: String,
    },
    MissingArgument {
        message: String,
        argument: &'static str,
    },
    UnknownArgument {
        message: String,
        argument: String,
    },
}

impl DiagnosticMessageCatalogProblemJson {
    pub(super) fn from_problem(problem: &bray_diagnostics::DiagnosticMessageCatalogProblem) -> Self {
        use bray_diagnostics::DiagnosticMessageCatalogProblem as Problem;

        match problem {
            Problem::UnsupportedFormat { expected, actual } => {
                Self::UnsupportedFormat { expected: *expected, actual: *actual }
            }
            Problem::MessageSetMismatch { expected, actual } => {
                Self::MessageSetMismatch { expected: *expected, actual: *actual }
            }
            Problem::InvalidLocale(locale) => Self::InvalidLocale {
                locale: locale.structured_output_source().to_owned(),
            },
            Problem::NonCanonicalLocale { locale, canonical } => Self::NonCanonicalLocale {
                locale: locale.structured_output_source().to_owned(),
                canonical: canonical.as_str().to_owned(),
            },
            Problem::DuplicateLocale(locale) => Self::DuplicateLocale { locale: locale.as_str().to_owned() },
            Problem::MissingMessage(message) => Self::MissingMessage { message: message.as_str().to_owned() },
            Problem::UnknownMessage(message) => Self::UnknownMessage {
                message: message.structured_output_source().to_owned(),
            },
            Problem::DuplicateMessage(message) => Self::DuplicateMessage { message: message.as_str().to_owned() },
            Problem::EmptyTranslation(message) => Self::EmptyTranslation { message: message.as_str().to_owned() },
            Problem::MissingArgument { message, argument } => Self::MissingArgument {
                message: message.as_str().to_owned(),
                argument: argument.as_str(),
            },
            Problem::UnknownArgument { message, argument } => Self::UnknownArgument {
                message: message.as_str().to_owned(),
                argument: argument.structured_output_source().to_owned(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticArgName, DiagnosticMessageCatalogProblem};

    use super::DiagnosticMessageCatalogProblemJson;

    #[test]
    fn problems_preserve_the_message_and_argument_in_json() {
        let problem = DiagnosticMessageCatalogProblem::MissingArgument {
            message: bray_testing::diagnostic_name("label.name_reference"),
            argument: DiagnosticArgName::ReferencedName,
        };

        let json = serde_json::to_value(DiagnosticMessageCatalogProblemJson::from_problem(&problem))
            .expect("structured problem encoding");

        assert_eq!(
            json,
            serde_json::json!({
                "reason": "missing_argument",
                "message": "label.name_reference",
                "argument": DiagnosticArgName::ReferencedName.as_str(),
            })
        );
    }
}
