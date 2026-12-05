use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;

use bray_diagnostics::DiagnosticBag;
use bray_formatter::{FormatMode, FormatterConfiguration};
use bray_tooling::{
    OutputFormat, clap_styles, exit_code_from_diagnostics, render_styled_text,
    write_diagnostic_groups,
};
use clap::Parser;
use clap::error::ErrorKind;

use crate::configuration::load_configuration;
use crate::diagnostic::{
    DiagnosticGroup, configuration_error_diagnostic, format_files, format_standard_input,
};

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

    let configuration = match cli.config.as_deref() {
        Some(path) => match load_configuration(path) {
            Ok(configuration) => configuration,
            Err(error) => {
                let diagnostics = DiagnosticBag::single(configuration_error_diagnostic(error));

                return write_result(&[(diagnostics, None)], "", output_format, stdout, stderr);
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

        if stdin.read_to_end(&mut bytes).is_err() {
            return ExitCode::FAILURE;
        }

        match format_standard_input(&bytes, mode, &configuration) {
            Ok(formatted) => (Vec::new(), formatted),
            Err(group) => (vec![group], String::new()),
        }
    } else {
        (
            format_files(&cli.files, mode, &configuration, worker_count),
            String::new(),
        )
    };

    write_result(&diagnostics, &formatted, output_format, stdout, stderr)
}

fn write_result(
    diagnostics: &[DiagnosticGroup],
    formatted: &str,
    output_format: OutputFormat,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let groups = diagnostics
        .iter()
        .map(|(diagnostics, sources)| (diagnostics, sources.as_ref()));

    if stdout.write_all(formatted.as_bytes()).is_err()
        || write_diagnostic_groups(groups, output_format, stdout, stderr).is_err()
    {
        return ExitCode::FAILURE;
    }

    exit_code_from_diagnostics(&DiagnosticBag::merged_all(
        diagnostics.iter().map(|(diagnostics, _)| diagnostics),
    ))
}

fn write_clap_error(
    error: clap::Error,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let exit_code = if matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };

    let output = render_styled_text(&error.render());

    let destination = if exit_code == ExitCode::SUCCESS {
        stdout as &mut dyn Write
    } else {
        stderr as &mut dyn Write
    };

    if destination.write_all(output.as_bytes()).is_err() {
        return ExitCode::FAILURE;
    }

    exit_code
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

        let exit_code = run_with_io(
            ["brayfmt".into(), "-".into()],
            &mut input,
            &mut stdout,
            &mut stderr,
        );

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

        let (exit_code, _, stderr) = run(
            &[Path::new("--check"), broken.path(), unformatted.path()],
            b"",
        );

        assert_eq!(exit_code, ExitCode::FAILURE);
        assert_syntax_errors_reported(&stderr, broken.path());

        assert!(
            stderr.contains(&format!(
                "source needs formatting: {}",
                unformatted.path().display()
            )),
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
            stderr.contains(&format!(
                "has syntax errors and was not formatted: {}",
                path.display()
            )),
            "{stderr}"
        );

        assert!(
            stderr.contains(&format!("{}:1:38", path.display())),
            "{stderr}"
        );
    }

    fn read(path: &Path) -> Vec<u8> {
        std::fs::read(path)
            .unwrap_or_else(|error| panic!("test source {} must be readable: {error}", path.display()))
    }
}
