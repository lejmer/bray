use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticIoErrorKind, DiagnosticKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticSuggestion, DiagnosticSuggestionKind,
    SeverityKind,
};
use bray_formatter::{
    FormatBytesError, FormatFileError, FormatFileFailure, FormatFileOutcome, FormatMode,
    FormatterConfiguration, SourceSyntaxErrors, format_bytes,
    format_files as format_source_files,
};
use bray_source::{SourceOrigin, SourceStore};

use crate::configuration::ConfigurationError;

/// Diagnostics for one input with the sources their spans resolve against.
pub(crate) type DiagnosticGroup = (DiagnosticBag, Option<SourceStore>);

pub(crate) fn format_files(
    paths: &[PathBuf],
    mode: FormatMode,
    configuration: &FormatterConfiguration,
    worker_count: NonZeroUsize,
) -> Vec<DiagnosticGroup> {
    let mut groups = Vec::new();

    for (path, result) in paths.iter().zip(format_source_files(
        paths,
        mode,
        configuration,
        worker_count,
    )) {
        let id = DiagnosticId::from_index(groups.len());

        match result {
            Ok(FormatFileOutcome::WouldChange) => groups.push((
                DiagnosticBag::single(path_diagnostic(
                    id,
                    DiagnosticKind::FormatterSourceNotFormatted,
                    path,
                )),
                None,
            )),
            Ok(FormatFileOutcome::Unchanged | FormatFileOutcome::Written) => {}
            Err(error) => groups.push(file_error_diagnostics(id, error)),
        }
    }

    groups
}

pub(crate) fn format_standard_input(
    bytes: &[u8],
    mode: FormatMode,
    configuration: &FormatterConfiguration,
) -> Result<String, DiagnosticGroup> {
    let path = Path::new("-");

    let formatted = format_bytes(bytes, SourceOrigin::stdin(), configuration)
        .map_err(|error| source_error_diagnostics(DiagnosticId::new(0), path, error))?;

    if mode == FormatMode::Check {
        return if formatted.changed() {
            Err((
                DiagnosticBag::single(path_diagnostic(
                    DiagnosticId::new(0),
                    DiagnosticKind::FormatterSourceNotFormatted,
                    path,
                )),
                None,
            ))
        } else {
            Ok(String::new())
        };
    }

    Ok(formatted.into_text())
}

pub(crate) fn configuration_error_diagnostic(error: ConfigurationError) -> Diagnostic {
    let id = DiagnosticId::new(0);

    match error {
        ConfigurationError::Read {
            path,
            io_error_kind,
        } => Diagnostic::new(
            id,
            DiagnosticKind::FormatterConfigurationReadFailed,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::file_path(path))
        .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(
            io_error_kind,
        ))),
        ConfigurationError::Malformed {
            path,
            parse_kind,
            line,
            column,
        } => path_diagnostic(id, DiagnosticKind::FormatterConfigurationMalformed, &path)
            .with_arg(DiagnosticArg::document_parse_kind(parse_kind))
            .with_arg(DiagnosticArg::document_line(line))
            .with_arg(DiagnosticArg::document_column(column)),
        ConfigurationError::UnknownRule { path, rule_name } => {
            path_diagnostic(id, DiagnosticKind::FormatterConfigurationUnknownRule, &path)
                .with_arg(DiagnosticArg::spelling(
                    bray_diagnostics::DiagnosticArgName::ReferencedName,
                    bray_diagnostics::DiagnosticSnippet::of(&rule_name),
                ))
        }
        ConfigurationError::InvalidMaximumLineWidth {
            path,
            maximum_line_width,
        } => path_diagnostic(
            id,
            DiagnosticKind::FormatterConfigurationInvalidMaximumWidth,
            &path,
        )
        .with_arg(DiagnosticArg::actual_count(maximum_line_width)),
    }
}

fn file_error_diagnostics(id: DiagnosticId, error: FormatFileError) -> DiagnosticGroup {
    let (path, failure) = error.into_parts();

    let diagnostic = match failure {
        FormatFileFailure::Read(io_error_kind) => Diagnostic::new(
            id,
            DiagnosticKind::SourceFileReadFailed,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::file_path(&path))
        .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(
            io_error_kind,
        )))
        .with_note(DiagnosticNote::new(
            DiagnosticNoteKind::SourceFileMustBeReadable,
        )),
        FormatFileFailure::Source(error) => return source_error_diagnostics(id, &path, error),
        FormatFileFailure::Write(io_error_kind) => {
            path_diagnostic(id, DiagnosticKind::FormatterSourceWriteFailed, &path).with_arg(
                DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(io_error_kind)),
            )
        }
    };

    (DiagnosticBag::single(diagnostic), None)
}

fn source_error_diagnostics(
    id: DiagnosticId,
    path: &Path,
    error: FormatBytesError,
) -> DiagnosticGroup {
    let diagnostic = match error {
        FormatBytesError::InvalidUtf8 { .. } => {
            path_diagnostic(id, DiagnosticKind::FormatterSourceInvalidUtf8, path)
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::SourceMustBeUtf8))
        }
        FormatBytesError::SourceTooLarge { byte_count } => {
            let diagnostic = path_diagnostic(id, DiagnosticKind::FormatterSourceTooLarge, path)
                .with_note(DiagnosticNote::new(
                    DiagnosticNoteKind::SourceTextOffsetsAreCompact,
                ));

            match DiagnosticArg::byte_count(byte_count) {
                Some(byte_count) => diagnostic.with_arg(byte_count),
                None => diagnostic,
            }
        }
        FormatBytesError::SyntaxErrors(errors) => {
            return syntax_error_diagnostics(id, path, errors);
        }
    };

    (DiagnosticBag::single(diagnostic), None)
}

/// Reports the unformatted source with the parser diagnostics that locate its
/// syntax errors.
fn syntax_error_diagnostics(
    id: DiagnosticId,
    path: &Path,
    errors: SourceSyntaxErrors,
) -> DiagnosticGroup {
    let (source, parser_diagnostics) = errors.into_parts();

    let diagnostics = DiagnosticBag::single(path_diagnostic(
        id,
        DiagnosticKind::FormatterSourceHasSyntaxErrors,
        path,
    ))
    .merged(&parser_diagnostics);

    let sources = SourceStore::from_snapshots(vec![source])
        .expect("formatter source snapshots are the first source of their own loader");

    (diagnostics, Some(sources))
}

fn path_diagnostic(id: DiagnosticId, kind: DiagnosticKind, path: &Path) -> Diagnostic {
    let diagnostic =
        Diagnostic::new(id, kind, SeverityKind::Error).with_arg(DiagnosticArg::file_path(path));

    if kind == DiagnosticKind::FormatterSourceNotFormatted {
        diagnostic
            .with_note(DiagnosticNote::new(
                DiagnosticNoteKind::SourceMustMatchFormatterOutput,
            ))
            .with_suggestion(DiagnosticSuggestion::manual(
                DiagnosticSuggestionKind::FormatSource,
            ))
    } else {
        diagnostic
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::num::NonZeroUsize;
    use std::path::PathBuf;

    use bray_diagnostics::{DiagnosticDocumentParseKind, DiagnosticId, DiagnosticKind};
    use bray_formatter::{FormatBytesError, FormatMode, FormatterConfiguration};

    use super::{
        ConfigurationError, configuration_error_diagnostic, format_files, format_standard_input,
        source_error_diagnostics,
    };

    #[test]
    fn formatter_source_failures_publish_exact_goal_state_diagnostics() {
        let configuration = FormatterConfiguration::default();

        let not_formatted =
            format_standard_input(b"module example;", FormatMode::Check, &configuration)
                .expect_err("unformatted standard input must fail check mode");

        bray_testing::assert_goal_state_diagnostic_kind(
            &not_formatted.0,
            DiagnosticKind::FormatterSourceNotFormatted,
        );

        let invalid_utf8 = format_standard_input(&[0xff], FormatMode::Write, &configuration)
            .expect_err("invalid UTF-8 must fail formatting");

        bray_testing::assert_goal_state_diagnostic_kind(
            &invalid_utf8.0,
            DiagnosticKind::FormatterSourceInvalidUtf8,
        );

        let syntax_errors = format_standard_input(
            b"module app; func main(){let value=$ badly ???;return value;}",
            FormatMode::Write,
            &configuration,
        )
        .expect_err("source with syntax errors must fail formatting");

        bray_testing::assert_goal_state_diagnostic_kind(
            &syntax_errors.0,
            DiagnosticKind::FormatterSourceHasSyntaxErrors,
        );

        let (too_large, _) = source_error_diagnostics(
            DiagnosticId::new(0),
            std::path::Path::new("large.bray"),
            FormatBytesError::SourceTooLarge {
                byte_count: usize::MAX,
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &too_large,
            DiagnosticKind::FormatterSourceTooLarge,
        );

        let file = bray_testing::TemporaryFile::write("readonly.bray", b"module example;");

        // Atomic replacement on Unix requires a writable containing directory.
        let permission_target = if cfg!(unix) {
            file.path()
                .parent()
                .expect("temporary file has a private directory")
        } else {
            file.path()
        };

        let original_permissions = std::fs::metadata(permission_target)
            .unwrap_or_else(|error| panic!("test file metadata must be readable: {error}"))
            .permissions();

        let mut permissions = original_permissions.clone();

        permissions.set_readonly(true);

        std::fs::set_permissions(permission_target, permissions)
            .unwrap_or_else(|error| panic!("test file must become read-only: {error}"));

        let write_failed = format_files(
            &[file.path().to_path_buf()],
            FormatMode::Write,
            &configuration,
            NonZeroUsize::MIN,
        );

        std::fs::set_permissions(permission_target, original_permissions)
            .unwrap_or_else(|error| panic!("test file permissions must be restored: {error}"));

        let [(write_failed, _)] = write_failed.as_slice() else {
            panic!("one failed file must produce one diagnostic group: {write_failed:#?}");
        };

        bray_testing::assert_goal_state_diagnostic_kind(
            write_failed,
            DiagnosticKind::FormatterSourceWriteFailed,
        );
    }

    #[test]
    fn formatter_configuration_failures_publish_goal_state_diagnostics() {
        let path = PathBuf::from("brayfmt.json");

        let read = bray_diagnostics::DiagnosticBag::single(configuration_error_diagnostic(
            ConfigurationError::Read {
                path: path.clone(),
                io_error_kind: ErrorKind::PermissionDenied,
            },
        ));

        bray_testing::assert_goal_state_diagnostic_kind(
            &read,
            DiagnosticKind::FormatterConfigurationReadFailed,
        );

        let malformed = bray_diagnostics::DiagnosticBag::single(configuration_error_diagnostic(
            ConfigurationError::Malformed {
                path: path.clone(),
                parse_kind: DiagnosticDocumentParseKind::Syntax,
                line: 2,
                column: 4,
            },
        ));

        bray_testing::assert_goal_state_diagnostic_kind(
            &malformed,
            DiagnosticKind::FormatterConfigurationMalformed,
        );

        let unknown_rule = bray_diagnostics::DiagnosticBag::single(configuration_error_diagnostic(
            ConfigurationError::UnknownRule {
                path: path.clone(),
                rule_name: serde_json::from_value(serde_json::Value::from("unknown"))
                    .expect("fixture rule name decodes"),
            },
        ));

        bray_testing::assert_goal_state_diagnostic_kind(
            &unknown_rule,
            DiagnosticKind::FormatterConfigurationUnknownRule,
        );

        let invalid_width = bray_diagnostics::DiagnosticBag::single(
            configuration_error_diagnostic(ConfigurationError::InvalidMaximumLineWidth {
                path,
                maximum_line_width: 0,
            }),
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &invalid_width,
            DiagnosticKind::FormatterConfigurationInvalidMaximumWidth,
        );
    }
}
