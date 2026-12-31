use std::process::ExitCode;

use bray_diagnostics::{
    DiagnosticBag, DiagnosticDocumentParseKind, DiagnosticForeignText, DiagnosticProjectCommandFailure,
    DiagnosticProjectOperation,
};
use bray_symbols::ProductIdentity;
use bray_tooling::OutputFormat;

use crate::tack::error::operation_diagnostics;
use crate::tack::result::TackRunResult;
use crate::tack::tool::ToolOutput;

pub(super) fn result_from_operation(
    operation: Result<(), DiagnosticBag>,
    output_format: OutputFormat,
) -> TackRunResult {
    match operation {
        Ok(()) => TackRunResult::new(ExitCode::SUCCESS, DiagnosticBag::new(), output_format),
        Err(diagnostics) => failure(diagnostics, output_format),
    }
}

pub(super) fn result_from_outputs(outputs: Vec<ToolOutput>, output_format: OutputFormat) -> TackRunResult {
    if output_format == OutputFormat::Json && outputs.len() > 1 {
        return aggregate_json_outputs(outputs, output_format);
    }

    let success = outputs.iter().all(ToolOutput::success);
    let mut stdout = String::new();
    let mut stderr = String::new();

    for output in outputs {
        let (child_success, code, subject, child_stdout, child_stderr) = output.into_parts();

        stdout.push_str(&child_stdout);

        // Each compiler separates only its own text diagnostics.
        if output_format == OutputFormat::Text && !stderr.is_empty() && !child_stderr.is_empty() {
            stderr.push('\n');
        }

        stderr.push_str(&child_stderr);

        if compiler_output_missing(child_success, output_format, &child_stdout, &child_stderr) {
            return missing_compiler_output(subject, code, output_format, stdout, stderr);
        }
    }

    TackRunResult::with_output(exit_code(success), DiagnosticBag::new(), output_format, stdout, stderr)
}

pub(super) fn result_from_output(output: ToolOutput, output_format: OutputFormat) -> TackRunResult {
    let (success, _, _, stdout, stderr) = output.into_parts();

    TackRunResult::with_output(exit_code(success), DiagnosticBag::new(), output_format, stdout, stderr)
}

fn aggregate_json_outputs(outputs: Vec<ToolOutput>, output_format: OutputFormat) -> TackRunResult {
    match CompilerJsonReports::collect(outputs, output_format) {
        Ok(reports) => reports.into_result(output_format).0,
        Err(failure) => failure,
    }
}

/// Returns the result of test product builds and, for JSON output, the build diagnostics that the test report carries.
///
/// JSON outputs are validated and aggregated for every product count, so the diagnostics come from the same checked
/// compiler reports as the aggregated build result.
pub(super) fn test_build_result(
    outputs: Vec<ToolOutput>,
    output_format: OutputFormat,
) -> (TackRunResult, Vec<serde_json::Value>) {
    if output_format != OutputFormat::Json || outputs.is_empty() {
        return (result_from_outputs(outputs, output_format), Vec::new());
    }

    match CompilerJsonReports::collect(outputs, output_format) {
        Ok(reports) => reports.into_result(output_format),
        Err(failure) => (failure, Vec::new()),
    }
}

/// The diagnostics and artifacts that compiler JSON reports published, with the compilers' standard error.
struct CompilerJsonReports {
    success: bool,
    diagnostics: Vec<serde_json::Value>,
    artifacts: Vec<serde_json::Value>,
    stderr: String,
}

impl CompilerJsonReports {
    fn collect(outputs: Vec<ToolOutput>, output_format: OutputFormat) -> Result<Self, TackRunResult> {
        let success = outputs.iter().all(ToolOutput::success);
        let mut diagnostics = Vec::new();
        let mut artifacts = Vec::new();
        let mut stderr = String::new();

        for output in outputs {
            let (child_success, exit_code, subject, stdout, child_stderr) = output.into_parts();

            stderr.push_str(&child_stderr);

            if compiler_output_missing(child_success, output_format, &stdout, &child_stderr) {
                return Err(missing_compiler_output(
                    subject,
                    exit_code,
                    output_format,
                    String::new(),
                    stderr,
                ));
            }

            let product = subject.expect("compiler outputs name the product they compiled");

            let invalid = |problem, detail, mut stderr: String| {
                append_invalid_compiler_stdout(&mut stderr, &stdout);

                TackRunResult::with_output(
                    ExitCode::FAILURE,
                    compiler_json_failure(product.clone(), exit_code, problem, detail),
                    output_format,
                    String::new(),
                    stderr,
                )
            };

            let mut report = match serde_json::from_str::<serde_json::Value>(&stdout) {
                Ok(report) => report,
                Err(error) => {
                    return Err(invalid(
                        DiagnosticDocumentParseKind::Syntax,
                        Some(DiagnosticForeignText::of(&error)),
                        stderr,
                    ));
                }
            };

            let Some(entries) = report.get_mut("diagnostics").and_then(serde_json::Value::as_array_mut) else {
                return Err(invalid(DiagnosticDocumentParseKind::Schema, None, stderr));
            };

            diagnostics.append(entries);

            if let Some(entries) = report.get_mut("artifacts").and_then(serde_json::Value::as_array_mut) {
                artifacts.append(entries);
            }
        }

        Ok(Self { success, diagnostics, artifacts, stderr })
    }

    fn into_result(self, output_format: OutputFormat) -> (TackRunResult, Vec<serde_json::Value>) {
        let stdout = match serde_json::to_string_pretty(&serde_json::json!({
            "has_errors": !self.success,
            "diagnostics": &self.diagnostics,
            "artifacts": &self.artifacts,
        })) {
            Ok(stdout) => format!("{stdout}\n"),
            Err(error) => {
                let failure = TackRunResult::with_output(
                    ExitCode::FAILURE,
                    operation_diagnostics(DiagnosticProjectCommandFailure::Document {
                        operation: DiagnosticProjectOperation::CompilerJsonOutput,
                        path: None,
                        problem: DiagnosticDocumentParseKind::Serialization,
                        detail: Some(DiagnosticForeignText::of(&error)),
                    }),
                    output_format,
                    String::new(),
                    self.stderr,
                );

                return (failure, Vec::new());
            }
        };

        let result = TackRunResult::with_output(
            exit_code(self.success),
            DiagnosticBag::new(),
            output_format,
            stdout,
            self.stderr,
        );

        (result, self.diagnostics)
    }
}

fn compiler_output_missing(success: bool, output_format: OutputFormat, stdout: &str, stderr: &str) -> bool {
    if success || !stdout.trim().is_empty() {
        return false;
    }

    output_format == OutputFormat::Json || stderr.trim().is_empty()
}

/// The exit code of a Windows program that couldn't start because a DLL is missing. Unix exit codes are smaller.
const STATUS_DLL_NOT_FOUND: u32 = 0xC000_0135;

fn missing_compiler_output(
    subject: Option<ProductIdentity>,
    code: Option<i32>,
    output_format: OutputFormat,
    stdout: String,
    stderr: String,
) -> TackRunResult {
    let product =
        bray_diagnostics::DiagnosticName::of(&subject.expect("compiler outputs name the product they compiled"));

    let program = std::path::PathBuf::from("brayc");

    let failure = if code.is_some_and(|code| code.cast_unsigned() == STATUS_DLL_NOT_FOUND) {
        DiagnosticProjectCommandFailure::CompilerLibraryMissing { product, program }
    } else {
        DiagnosticProjectCommandFailure::CompilerOutputMissing { product, program, code }
    };

    TackRunResult::with_output(
        ExitCode::FAILURE,
        operation_diagnostics(failure),
        output_format,
        stdout,
        stderr,
    )
}

fn compiler_json_failure(
    product: ProductIdentity,
    code: Option<i32>,
    problem: DiagnosticDocumentParseKind,
    detail: Option<DiagnosticForeignText>,
) -> DiagnosticBag {
    operation_diagnostics(DiagnosticProjectCommandFailure::CompilerOutputInvalid {
        product: bray_diagnostics::DiagnosticName::of(&product),
        program: std::path::PathBuf::from("brayc"),
        code,
        problem,
        detail,
    })
}

fn append_invalid_compiler_stdout(stderr: &mut String, stdout: &str) {
    if stdout.is_empty() {
        return;
    }

    if !stderr.is_empty() && !stderr.ends_with('\n') {
        stderr.push('\n');
    }

    stderr.push_str("compiler structured output:\n");
    stderr.push_str(stdout);

    if !stderr.ends_with('\n') {
        stderr.push('\n');
    }
}

pub(super) fn failure(diagnostics: DiagnosticBag, output_format: OutputFormat) -> TackRunResult {
    TackRunResult::new(ExitCode::FAILURE, diagnostics, output_format)
}

const fn exit_code(success: bool) -> ExitCode {
    if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticArgValue, DiagnosticDocumentParseKind, DiagnosticKind, DiagnosticNoteKind,
        DiagnosticProjectCommandFailure,
    };
    use bray_tooling::OutputFormat;

    use super::{result_from_outputs, test_build_result};
    use crate::tack::tool::ToolOutput;

    #[test]
    fn single_product_test_builds_return_their_json_warnings() {
        let warning = serde_json::json!({ "kind": "binding_unused_using", "severity": "warning" });

        let output = ToolOutput::new(
            true,
            serde_json::json!({
                "has_errors": false,
                "diagnostics": [warning.clone()],
            })
            .to_string(),
            "progress\n".to_owned(),
        )
        .with_subject(product("example", "tests"));

        let (result, diagnostics) = test_build_result(vec![output], OutputFormat::Json);

        assert_eq!(result.exit_code(), std::process::ExitCode::SUCCESS);
        assert_eq!(result.stderr(), "progress\n");
        assert_eq!(diagnostics, [warning]);

        let (result, diagnostics) = test_build_result(Vec::new(), OutputFormat::Json);

        assert_eq!(result.exit_code(), std::process::ExitCode::SUCCESS);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn single_product_test_builds_report_invalid_json_with_product_and_exit_code() {
        for stdout in ["{not-json", "{\"has_errors\": false}"] {
            let output = ToolOutput::from_process(true, Some(0), stdout.to_owned(), String::new())
                .with_subject(product("example", "tests"));

            let (result, diagnostics) = test_build_result(vec![output], OutputFormat::Json);

            assert!(diagnostics.is_empty());
            assert_eq!(result.stderr(), format!("compiler structured output:\n{stdout}\n"));

            let failure = result
                .diagnostics()
                .by_kind(DiagnosticKind::ProjectCommandFailed)
                .next()
                .and_then(|diagnostic| {
                    diagnostic.args().iter().find_map(|argument| match argument.value() {
                        DiagnosticArgValue::ProjectCommandFailure(failure) => Some(failure.clone()),
                        _ => None,
                    })
                })
                .expect("invalid test build output must keep its structured cause");

            assert!(matches!(
                failure,
                DiagnosticProjectCommandFailure::CompilerOutputInvalid {
                    ref product,
                    code: Some(0),
                    ..
                } if product == "example/tests"
            ));
        }
    }

    #[test]
    fn aggregated_build_json_retains_complete_artifact_paths() {
        let output = ToolOutput::new(
            true,
            serde_json::json!({
                "has_errors": false,
                "diagnostics": [],
                "artifacts": ["build/native/debug/hello_world/application.exe"]
            })
            .to_string(),
            String::new(),
        )
        .with_subject(product("hello_world", "application"));

        let result = result_from_outputs(vec![output, empty_output()], OutputFormat::Json);

        let report: serde_json::Value = serde_json::from_str(result.stdout())
            .unwrap_or_else(|error| panic!("aggregated build JSON must parse: {error}"));

        assert_eq!(report["artifacts"][0], "build/native/debug/hello_world/application.exe");
    }

    #[test]
    fn failed_compiler_outputs_retain_product_exit_and_error_context() {
        let output = ToolOutput::from_process(
            false,
            Some(-1_073_741_575),
            String::new(),
            "native compiler failure\n".to_owned(),
        )
        .with_subject(product("std", "api"));

        let result = result_from_outputs(vec![output, empty_output()], OutputFormat::Json);

        assert_eq!(result.stderr(), "native compiler failure\n");

        assert_missing_output_failure(&result, "std/api", Some(-1_073_741_575));
    }

    #[test]
    fn failed_text_compiler_without_output_reports_the_process_failure() {
        let output = ToolOutput::from_process(false, Some(-1_073_741_819), String::new(), String::new())
            .with_subject(product("hello_world", "application"));

        let result = result_from_outputs(vec![output], OutputFormat::Text);

        assert_missing_output_failure(&result, "hello_world/application", Some(-1_073_741_819));
    }

    #[test]
    fn a_compiler_that_lacks_a_library_on_windows_says_what_to_copy() {
        for format in [OutputFormat::Text, OutputFormat::Json] {
            let output = ToolOutput::from_process(false, Some(-1_073_741_515), String::new(), String::new())
                .with_subject(product("hello_world", "application"));

            let result = result_from_outputs(vec![output], format);

            bray_testing::assert_goal_state_diagnostic_kind(
                result.diagnostics(),
                DiagnosticKind::ProjectCommandFailed,
            );

            let diagnostic = result.diagnostics().iter().next().expect("the failed start has a diagnostic");

            assert_eq!(diagnostic.notes()[0].kind(), DiagnosticNoteKind::CopyLlvmLibraryToCompiler);

            assert!(diagnostic.args().iter().any(|argument| matches!(
                argument.value(),
                DiagnosticArgValue::ProjectCommandFailure(
                    DiagnosticProjectCommandFailure::CompilerLibraryMissing { product, .. }
                ) if product == "hello_world/application"
            )));
        }
    }

    #[test]
    fn failed_text_compiler_preserves_its_diagnostic_output() {
        let output = ToolOutput::from_process(false, Some(1), String::new(), "compiler diagnostic\n".to_owned())
            .with_subject(product("hello_world", "application"));

        let result = result_from_outputs(vec![output], OutputFormat::Text);

        assert!(result.diagnostics().is_empty());
        assert_eq!(result.stderr(), "compiler diagnostic\n");
    }

    #[test]
    fn text_diagnostics_from_several_compilers_stay_separated() {
        let library =
            ToolOutput::from_process(true, Some(0), String::new(), "library warning\n\nlibrary warning\n".to_owned())
                .with_subject(product("determinism", "library"));

        let silent = ToolOutput::from_process(true, Some(0), String::new(), String::new())
            .with_subject(product("determinism", "support"));

        let tests = ToolOutput::from_process(true, Some(0), String::new(), "tests warning\n".to_owned())
            .with_subject(product("determinism", "tests"));

        let result = result_from_outputs(vec![library, silent, tests], OutputFormat::Text);

        assert_eq!(result.stderr(), "library warning\n\nlibrary warning\n\ntests warning\n");
    }

    #[test]
    fn malformed_compiler_outputs_retain_raw_output_and_structured_context() {
        let output = ToolOutput::from_process(false, Some(17), "{not-json".to_owned(), "child stderr\n".to_owned())
            .with_subject(product("std", "api"));

        let result = result_from_outputs(vec![output, empty_output()], OutputFormat::Json);

        assert_eq!(result.stderr(), "child stderr\ncompiler structured output:\n{not-json\n");

        let diagnostic = result
            .diagnostics()
            .by_kind(DiagnosticKind::ProjectCommandFailed)
            .next()
            .expect("invalid compiler output must produce a project-command diagnostic");

        let failure = diagnostic
            .args()
            .iter()
            .find_map(|argument| match argument.value() {
                DiagnosticArgValue::ProjectCommandFailure(failure) => Some(failure),
                _ => None,
            })
            .expect("project-command diagnostic must retain its structured cause");

        let DiagnosticProjectCommandFailure::CompilerOutputInvalid { product, program, code, problem, detail } =
            failure
        else {
            panic!("unexpected compiler-output failure: {failure:?}");
        };

        assert_eq!(product, "std/api");
        assert_eq!(program, &std::path::PathBuf::from("brayc"));
        assert_eq!(*code, Some(17));
        assert_eq!(*problem, DiagnosticDocumentParseKind::Syntax);
        assert!(detail.as_ref().is_some_and(|detail| !detail.as_str().is_empty()));
    }

    fn product(package: &str, name: &str) -> bray_symbols::ProductIdentity {
        bray_symbols::ProductIdentity::try_new(
            bray_symbols::PackageIdentity::try_new(package).expect("fixture package identity must be valid"),
            name,
        )
        .expect("fixture product identity must be valid")
    }

    fn empty_output() -> ToolOutput {
        ToolOutput::new(
            true,
            serde_json::json!({
                "has_errors": false,
                "diagnostics": []
            })
            .to_string(),
            String::new(),
        )
        .with_subject(product("hello_world", "support"))
    }

    fn assert_missing_output_failure(result: &crate::tack::result::TackRunResult, product: &str, code: Option<i32>) {
        let diagnostic = result
            .diagnostics()
            .by_kind(DiagnosticKind::ProjectCommandFailed)
            .next()
            .expect("missing compiler output must produce a project-command diagnostic");

        let failure = diagnostic
            .args()
            .iter()
            .find_map(|argument| match argument.value() {
                DiagnosticArgValue::ProjectCommandFailure(failure) => Some(failure),
                _ => None,
            })
            .expect("project-command diagnostic must retain its structured cause");

        assert_eq!(
            failure,
            &DiagnosticProjectCommandFailure::CompilerOutputMissing {
                product: bray_testing::diagnostic_name(product),
                program: std::path::PathBuf::from("brayc"),
                code,
            }
        );
    }
}
