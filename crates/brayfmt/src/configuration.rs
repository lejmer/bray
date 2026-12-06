use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use bray_diagnostics::DiagnosticDocumentParseKind;
use bray_formatter::{FormatterConfiguration, FormatterParameter, FormatterRule};
use serde::Deserialize;

#[derive(Debug)]
pub(crate) enum ConfigurationError {
    Read {
        path: PathBuf,
        io_error_kind: io::ErrorKind,
    },
    Malformed {
        path: PathBuf,
        parse_kind: DiagnosticDocumentParseKind,
        line: u64,
        column: u64,
    },
    UnknownRule {
        path: PathBuf,
        rule_name: RuleName,
    },
    InvalidMaximumLineWidth {
        path: PathBuf,
        maximum_line_width: u64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigurationFile {
    maximum_line_width: Option<u64>,
    #[serde(default)]
    rules: BTreeMap<RuleName, bool>,
}

/// A rule name decoded from a formatter configuration file.
///
/// Only configuration decoding creates it.
#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(transparent)]
pub(crate) struct RuleName(Box<str>);

impl RuleName {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl bray_diagnostics::DiagnosticSnippetSource for RuleName {
    fn diagnostic_snippet(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.as_str())
    }
}

pub(crate) fn load_configuration(
    path: &Path,
) -> Result<FormatterConfiguration, ConfigurationError> {
    let bytes = fs::read(path).map_err(|error| ConfigurationError::Read {
        path: path.to_path_buf(),
        io_error_kind: error.kind(),
    })?;

    let file = serde_json::from_slice::<ConfigurationFile>(&bytes).map_err(|error| {
        ConfigurationError::Malformed {
            path: path.to_path_buf(),
            parse_kind: DiagnosticDocumentParseKind::from(error.classify()),
            line: u64::try_from(error.line()).unwrap_or(u64::MAX),
            column: u64::try_from(error.column()).unwrap_or(u64::MAX),
        }
    })?;

    let mut configuration = FormatterConfiguration::default();

    if let Some(maximum_line_width) = file.maximum_line_width {
        let maximum_line_width = FormatterParameter::MaximumLineWidth
            .schema()
            .validate(maximum_line_width)
            .ok_or_else(|| ConfigurationError::InvalidMaximumLineWidth {
                path: path.to_path_buf(),
                maximum_line_width,
            })?;

        configuration = configuration.with_maximum_line_width(maximum_line_width);
    }

    for (rule_name, enabled) in file.rules {
        let Some(rule) = FormatterRule::from_name(rule_name.as_str()) else {
            return Err(ConfigurationError::UnknownRule {
                path: path.to_path_buf(),
                rule_name,
            });
        };

        configuration = configuration.with_rule(rule, enabled);
    }

    Ok(configuration)
}

#[cfg(test)]
mod tests {
    use bray_formatter::FormatterRule;
    use bray_testing::TemporaryFile;

    use super::{ConfigurationError, load_configuration};

    #[test]
    fn configuration_files_resolve_width_and_rule_overrides() {
        let file = TemporaryFile::write(
            "brayfmt.json",
            br#"{
                "maximum_line_width": 88,
                "rules": {
                    "indentation": false,
                    "simplify-nested-if": true
                }
            }"#,
        );

        let configuration = load_configuration(file.path())
            .unwrap_or_else(|error| panic!("configuration should load: {error:?}"));

        assert_eq!(configuration.maximum_line_width(), 88);
        assert!(!configuration.is_enabled(FormatterRule::Indentation));
        assert!(configuration.is_enabled(FormatterRule::SimplifyNestedIf));
    }

    #[test]
    fn configuration_decoding_accepts_the_complete_rule_inventory() {
        for rule in FormatterRule::ALL {
            let enabled = !rule.descriptor().enabled_by_default;
            let document = serde_json::json!({"rules": {rule.as_str(): enabled}});
            let bytes = serde_json::to_vec(&document).expect("configuration must serialize");
            let file = TemporaryFile::write("rule.json", &bytes);

            let configuration = load_configuration(file.path())
                .unwrap_or_else(|error| panic!("{} must decode: {error:?}", rule.as_str()));

            assert_eq!(configuration.is_enabled(*rule), enabled);
        }
    }

    #[test]
    fn configuration_files_reject_unknown_rules_and_invalid_widths() {
        let unknown = TemporaryFile::write(
            "unknown-brayfmt.json",
            br#"{"rules":{"unknown-rule":true}}"#,
        );

        let invalid_width =
            TemporaryFile::write("invalid-width-brayfmt.json", br#"{"maximum_line_width":0}"#);

        let unknown = load_configuration(unknown.path())
            .expect_err("unknown formatting rule must be rejected");

        let invalid_width =
            load_configuration(invalid_width.path()).expect_err("zero line width must be rejected");

        assert!(matches!(
            unknown,
            ConfigurationError::UnknownRule { rule_name, .. } if rule_name.as_str() == "unknown-rule"
        ));

        assert!(matches!(
            invalid_width,
            ConfigurationError::InvalidMaximumLineWidth {
                maximum_line_width: 0,
                ..
            }
        ));
    }
}
