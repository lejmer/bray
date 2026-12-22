use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;

use bray_diagnostics::{
    DiagnosticBag, DiagnosticId, DiagnosticIoErrorKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
};
use bray_formatter::{FormatMode, FormatterConfiguration};
use bray_messages::DiagnosticRenderer;
use bray_tooling::{
    MessageCatalogArguments, OutputFormat, clap_styles, exit_code_from_diagnostics, render_styled_text,
    write_diagnostic_groups,
};
use clap::Parser;
use clap::error::ErrorKind;

use crate::configuration::load_configuration;
use crate::diagnostic::{DiagnosticGroup, configuration_error_diagnostic, format_files, format_standard_input};

pub(crate) fn run(arguments: impl IntoIterator<Item = OsString>) -> ExitCode {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    run_with_io(arguments, &mut io::stdin(), &mut stdout, &mut stderr)
}

fn run_with_io(
    arguments: impl IntoIterator<Item = OsString>,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let cli = match Cli::try_parse_from(arguments) {
        Ok(cli) => cli,
        Err(error) => return write_clap_error(error, stdout, stderr),
    };

    let output_format = cli.format;

    let renderer = match cli.messages.into_renderer() {
        Ok(renderer) => renderer,
        Err(diagnostics) => {
            let renderer = DiagnosticRenderer::english();

            return write_result(&[(diagnostics, None)], "", renderer, output_format, stdout, stderr);
        }
    };

    let configuration = match cli.config.as_deref() {
        Some(path) => match load_configuration(path) {
            Ok(configuration) => configuration,
            Err(error) => {
                let diagnostics = DiagnosticBag::single(configuration_error_diagnostic(error));

                return write_result(&[(diagnostics, None)], "", renderer, output_format, stdout, stderr);
            }
        },
        None => FormatterConfiguration::default(),
    };

    let mode = if cli.check {
        FormatMode::Check
    } else {
        FormatMode::Write
    };

    let worker_count = cli
        .cpu_count
        .unwrap_or_else(|| std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN));

    let (diagnostics, formatted) = if cli.files.as_slice() == [PathBuf::from("-")] {
        let mut bytes = Vec::new();

        if let Err(error) = stdin.read_to_end(&mut bytes) {
            let diagnostics = stream_failure(DiagnosticProjectOperation::StandardInput, &error);

            return write_result(&[(diagnostics, None)], "", renderer, output_format, stdout, stderr);
        }

        match format_standard_input(&bytes, mode, &configuration) {
            Ok(formatted) => (Vec::new(), formatted),
            Err(group) => (vec![group], String::new()),
        }
    } else {
        (format_files(&cli.files, mode, &configuration, worker_count), String::new())
    };

    write_result(&diagnostics, &formatted, renderer, output_format, stdout, stderr)
}

fn write_result(
    diagnostics: &[DiagnosticGroup],
    formatted: &str,
    renderer: DiagnosticRenderer,
    output_format: OutputFormat,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let groups = diagnostics.iter().map(|(diagnostics, sources)| (diagnostics, sources.as_ref()));

    if let Err(error) = stdout.write_all(formatted.as_bytes()) {
        return report_standard_output_failure(&error, renderer, stderr);
    }

    if let Err(error) = write_diagnostic_groups(groups, renderer, output_format, stdout, stderr) {
        return match output_format {
            // JSON diagnostics go to standard output, so standard error can still report the failure.
            OutputFormat::Json => report_standard_output_failure(&error, renderer, stderr),
            // Text diagnostics go to standard error, which itself failed, so no stream remains to report on.
            OutputFormat::Text => ExitCode::FAILURE,
        };
    }

    exit_code_from_diagnostics(&DiagnosticBag::merged_all(
        diagnostics.iter().map(|(diagnostics, _)| diagnostics),
    ))
}

fn stream_failure(operation: DiagnosticProjectOperation, error: &io::Error) -> DiagnosticBag {
    DiagnosticBag::single(
        DiagnosticProjectCommandFailure::HostIo {
            operation,
            error: DiagnosticIoErrorKind::from(error.kind()),
        }
        .diagnostic(DiagnosticId::new(0)),
    )
}

fn write_clap_error(error: clap::Error, stdout: &mut impl Write, stderr: &mut impl Write) -> ExitCode {
    let exit_code = if matches!(error.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };

    let output = render_styled_text(&error.render());

    if exit_code == ExitCode::SUCCESS {
        return match stdout.write_all(output.as_bytes()) {
            Ok(()) => exit_code,
            Err(error) => report_standard_output_failure(&error, DiagnosticRenderer::english(), stderr),
        };
    }

    // rust-style: allow(discarded-failure-cause, reason = "standard error itself failed, so no stream remains to report the failure on")
    if stderr.write_all(output.as_bytes()).is_err() {
        return ExitCode::FAILURE;
    }

    exit_code
}

/// Reports a failed standard-output write on standard error as text, because standard output is unusable.
fn report_standard_output_failure(
    error: &io::Error,
    renderer: DiagnosticRenderer,
    stderr: &mut impl Write,
) -> ExitCode {
    let diagnostics = stream_failure(DiagnosticProjectOperation::StandardOutput, error);

    write_diagnostic_groups([(&diagnostics, None)], renderer, OutputFormat::Text, &mut io::sink(), stderr).ok();

    ExitCode::FAILURE
}

#[derive(Debug, Parser)]
#[command(
    name = "brayfmt",
    version = env!("CARGO_PKG_VERSION"),
    about = bray_messages::command_help::FORMATTER_ABOUT,
    styles = clap_styles()
)]
struct Cli {
    #[arg(long, help = bray_messages::command_help::FORMAT_CHECK)]
    check: bool,
    #[arg(
        long,
        value_enum,
        default_value = "text",
        help = bray_messages::command_help::OUTPUT_FORMAT
    )]
    format: OutputFormat,
    #[command(flatten)]
    messages: MessageCatalogArguments,
    #[arg(
        long,
        value_name = "FILE",
        help = bray_messages::command_help::FORMAT_CONFIG
    )]
    config: Option<PathBuf>,
    #[arg(
        long,
        value_name = "N",
        help = bray_messages::command_help::CPU_COUNT
    )]
    cpu_count: Option<NonZeroUsize>,
    #[arg(
        value_name = "FILE",
        required = true,
        help = bray_messages::command_help::SOURCE_FILE
    )]
    files: Vec<PathBuf>,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;
    use std::ffi::OsString;
    use std::io::Cursor;
    use std::path::Path;
    use std::process::ExitCode;

    use bray_testing::TemporaryFile;

    use super::{Cli, run_with_io};

    const SOURCE_WITH_SYNTAX_ERRORS: &[u8] = b"module broken; func main(){let value=$;}";

    #[test]
    fn formatter_help_describes_every_public_argument_and_value() {
        let mut command = Cli::command();

        bray_testing::assert_complete_command_help(&mut command);

        let help = command.render_long_help().to_string();

        assert!(help.contains("--check"));
        assert!(help.contains("without rewriting"));
        assert!(help.contains("<FILE>..."));
        assert!(help.contains("Use - for standard input"));
    }

    #[test]
    fn formats_standard_input_for_pipeline_use() {
        let mut input = Cursor::new(b"module example;".to_vec());
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_io(["brayfmt".into(), "-".into()], &mut input, &mut stdout, &mut stderr);

        assert_eq!(exit_code, ExitCode::SUCCESS);
        assert_eq!(stdout, b"module example;\n");
        assert!(stderr.is_empty());
    }

    #[test]
    fn standard_input_with_syntax_errors_fails_and_writes_no_source() {
        let (exit_code, stdout, stderr) = run(&["-"], SOURCE_WITH_SYNTAX_ERRORS);

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stdout.is_empty(), "{stdout}");
        assert!(stderr.contains("has syntax errors and was not formatted: -"), "{stderr}");
        assert!(stderr.contains("<stdin>:1:38"), "{stderr}");
    }

    #[test]
    fn write_mode_reports_syntax_errors_and_formats_other_files() {
        let broken = TemporaryFile::write("broken.bray", SOURCE_WITH_SYNTAX_ERRORS);
        let valid = TemporaryFile::write("valid.bray", b"module valid;func main(){return;}");

        let (exit_code, _, stderr) = run(&[broken.path(), valid.path()], b"");

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert_syntax_errors_reported(&stderr, broken.path());
        assert_eq!(read(broken.path()), SOURCE_WITH_SYNTAX_ERRORS);

        assert_eq!(
            read(valid.path()),
            br#"module valid;

func main()
{
    return;
}
"#
        );
    }

    #[test]
    fn check_mode_reports_syntax_errors_and_checks_other_files() {
        let broken = TemporaryFile::write("broken.bray", SOURCE_WITH_SYNTAX_ERRORS);
        let unformatted = TemporaryFile::write("unformatted.bray", b"module unformatted;");

        let (exit_code, _, stderr) = run(&[Path::new("--check"), broken.path(), unformatted.path()], b"");

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert_syntax_errors_reported(&stderr, broken.path());

        assert!(
            stderr.contains(&format!("source needs formatting: {}", unformatted.path().display())),
            "{stderr}"
        );

        assert_eq!(read(broken.path()), SOURCE_WITH_SYNTAX_ERRORS);
        assert_eq!(read(unformatted.path()), b"module unformatted;");
    }

    #[test]
    fn json_output_reports_syntax_errors_as_errors() {
        let (exit_code, stdout, _) = run(&["--format", "json", "-"], SOURCE_WITH_SYNTAX_ERRORS);

        let report = serde_json::from_str::<serde_json::Value>(&stdout)
            .unwrap_or_else(|error| panic!("JSON output must parse: {error}: {stdout}"));

        let kinds = report["diagnostics"]
            .as_array()
            .unwrap_or_else(|| panic!("JSON output must list diagnostics: {stdout}"))
            .iter()
            .map(|diagnostic| diagnostic["kind"].as_str().unwrap_or_default())
            .collect::<Vec<_>>();

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert_eq!(report["has_errors"], serde_json::Value::Bool(true));

        // Parser diagnostics follow the formatter's report. Their exact kinds belong to the parser.
        assert_eq!(kinds.first(), Some(&"formatter_source_has_syntax_errors"));
        assert!(kinds.len() > 1, "{stdout}");
    }

    /// A stream whose every read and write is denied.
    struct DeniedStream;

    impl std::io::Read for DeniedStream {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }
    }

    impl std::io::Write for DeniedStream {
        fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }
    }

    #[test]
    fn unreadable_standard_input_reports_its_cause() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_io(
            [OsString::from("brayfmt"), OsString::from("-")],
            &mut DeniedStream,
            &mut stdout,
            &mut stderr,
        );

        let stderr = String::from_utf8_lossy(&stderr);

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.contains("could not read standard input"), "{stderr}");
        assert!(stderr.contains("permission denied"), "{stderr}");
    }

    #[test]
    fn unwritable_standard_output_reports_its_cause_on_standard_error() {
        let mut stderr = Vec::new();

        let exit_code = run_with_io(
            [OsString::from("brayfmt"), OsString::from("-")],
            &mut Cursor::new(b"module example;\n".to_vec()),
            &mut DeniedStream,
            &mut stderr,
        );

        let stderr = String::from_utf8_lossy(&stderr);

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.contains("could not write standard output"), "{stderr}");
        assert!(stderr.contains("permission denied"), "{stderr}");
    }

    #[test]
    fn unwritable_json_diagnostics_report_their_cause_on_standard_error() {
        let mut stderr = Vec::new();

        let exit_code = run_with_io(
            ["brayfmt", "--format", "json", "-"].map(OsString::from),
            &mut Cursor::new(SOURCE_WITH_SYNTAX_ERRORS.to_vec()),
            &mut DeniedStream,
            &mut stderr,
        );

        let stderr = String::from_utf8_lossy(&stderr);

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert!(stderr.contains("could not write standard output"), "{stderr}");
        assert!(stderr.contains("permission denied"), "{stderr}");
    }

    fn run(arguments: &[impl AsRef<std::ffi::OsStr>], input: &[u8]) -> (ExitCode, String, String) {
        let arguments = std::iter::once(OsString::from("brayfmt"))
            .chain(arguments.iter().map(|argument| argument.as_ref().to_owned()));

        let mut input = Cursor::new(input.to_vec());
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = run_with_io(arguments, &mut input, &mut stdout, &mut stderr);

        (
            exit_code,
            String::from_utf8_lossy(&stdout).into_owned(),
            String::from_utf8_lossy(&stderr).into_owned(),
        )
    }

    fn assert_syntax_errors_reported(stderr: &str, path: &Path) {
        assert!(
            stderr.contains(&format!("has syntax errors and was not formatted: {}", path.display())),
            "{stderr}"
        );

        assert!(stderr.contains(&format!("{}:1:38", path.display())), "{stderr}");
    }

    fn read(path: &Path) -> Vec<u8> {
        std::fs::read(path).unwrap_or_else(|error| panic!("test source {} must be readable: {error}", path.display()))
    }
}
