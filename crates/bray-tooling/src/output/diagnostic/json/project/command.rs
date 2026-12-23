use bray_diagnostics::DiagnosticLinkerDriverIdentity;
use serde::Serialize;

use super::execution::{
    DiagnosticProfileComparisonProblemJson, DiagnosticProfileValidationProblemJson,
    DiagnosticProjectProcessFailureJson, DiagnosticTestBatchProblemJson, DiagnosticTestExecutionPlanProblemJson,
    test_execution_plan_failure_json,
};
use super::inspection::DiagnosticInspectionFailureJson;
use super::message_catalog::DiagnosticMessageCatalogProblemJson;
use crate::output::diagnostic::json::{DiagnosticTestProtocolLimitExceededJson, DiagnosticTestProtocolMalformedJson};
use crate::output::path_to_output_string;

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticProjectDependencyCycleMemberJson {
    Package {
        identity: String,
    },
    Product {
        package: String,
        product: String,
    },
}

impl DiagnosticProjectDependencyCycleMemberJson {
    pub(in crate::output::diagnostic::json) fn from_member(
        member: &bray_diagnostics::DiagnosticProjectDependencyCycleMember,
    ) -> Self {
        use bray_diagnostics::DiagnosticProjectDependencyCycleMember as Member;

        match member {
            Member::Package { identity } => Self::Package { identity: identity.as_str().to_owned() },
            Member::Product { package, product } => Self::Product { package: package.into(), product: product.into() },
        }
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticLinkerDriverIdentityJson {
    kind: &'static str,
    name: String,
    capability_revision: String,
    toolchain_revision: String,
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticExternalToolExitJson {
    exit_code: Option<i32>,
    standard_output: DiagnosticExternalToolStreamCaptureJson,
    standard_error: DiagnosticExternalToolStreamCaptureJson,
}

impl DiagnosticExternalToolExitJson {
    pub(in crate::output::diagnostic::json) fn from_exit(exit: &bray_diagnostics::DiagnosticExternalToolExit) -> Self {
        Self {
            exit_code: exit.code(),
            standard_output: DiagnosticExternalToolStreamCaptureJson::from_capture(exit.standard_output()),
            standard_error: DiagnosticExternalToolStreamCaptureJson::from_capture(exit.standard_error()),
        }
    }
}

#[derive(Serialize)]
struct DiagnosticExternalToolStreamCaptureJson {
    text: String,
    original_byte_count: u64,
    captured_byte_count: u64,
    omitted_byte_count: u64,
    lossy_utf8: bool,
}

impl DiagnosticExternalToolStreamCaptureJson {
    fn from_capture(capture: &bray_diagnostics::DiagnosticExternalToolStreamCapture) -> Self {
        Self {
            text: capture.text().into(),
            original_byte_count: capture.original_byte_count(),
            captured_byte_count: capture.captured_byte_count(),
            omitted_byte_count: capture.omitted_byte_count(),
            lossy_utf8: capture.is_lossy_utf8(),
        }
    }
}

impl From<&DiagnosticLinkerDriverIdentity> for DiagnosticLinkerDriverIdentityJson {
    fn from(identity: &DiagnosticLinkerDriverIdentity) -> Self {
        Self {
            kind: identity.kind().as_str(),
            name: identity.name().into(),
            capability_revision: identity.capability_revision().into(),
            toolchain_revision: identity.toolchain_revision().into(),
        }
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticSourceInputJson {
    index: u64,
    kind: &'static str,
    origin: DiagnosticSourceInputOriginJson,
}

impl DiagnosticSourceInputJson {
    pub(in crate::output::diagnostic::json) fn from_input(input: &bray_diagnostics::DiagnosticSourceInput) -> Self {
        Self {
            index: input.index(),
            kind: input.kind().as_str(),
            origin: DiagnosticSourceInputOriginJson::from_origin(input.origin()),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
enum DiagnosticSourceInputOriginJson {
    File(String),
    Name(String),
    Uri(String),
    Missing,
}

impl DiagnosticSourceInputOriginJson {
    fn from_origin(origin: &bray_diagnostics::DiagnosticSourceInputOrigin) -> Self {
        match origin {
            bray_diagnostics::DiagnosticSourceInputOrigin::File(path) => Self::File(path_to_output_string(path)),
            bray_diagnostics::DiagnosticSourceInputOrigin::Name(name) => {
                Self::Name(name.structured_output_source().to_owned())
            }
            bray_diagnostics::DiagnosticSourceInputOrigin::Uri(uri) => {
                Self::Uri(uri.structured_output_source().to_owned())
            }
            bray_diagnostics::DiagnosticSourceInputOrigin::Missing => Self::Missing,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticUnsupportedEmissionReasonJson {
    ToolUnavailable {
        tool: &'static str,
        configured: Option<String>,
    },
    ToolInspectionFailed {
        tool: &'static str,
        path: String,
        error: &'static str,
    },
    InvalidToolFile {
        tool: &'static str,
        path: String,
    },
    MissingHostEnvironment {
        variable: &'static str,
    },
    InvalidHostEnvironment {
        variable: &'static str,
        value: String,
    },
    RuntimeProfileUnavailable {
        profile: String,
    },
}

impl DiagnosticUnsupportedEmissionReasonJson {
    pub(in crate::output::diagnostic::json) fn from_reason(
        reason: &bray_diagnostics::DiagnosticUnsupportedEmissionReason,
    ) -> Self {
        use bray_diagnostics::DiagnosticUnsupportedEmissionReason as Reason;

        match reason {
            Reason::ToolUnavailable { tool, configured } => Self::ToolUnavailable {
                tool: tool.as_str(),
                configured: configured.as_deref().map(path_to_output_string),
            },
            Reason::ToolInspectionFailed { tool, path, error } => Self::ToolInspectionFailed {
                tool: tool.as_str(),
                path: path_to_output_string(path),
                error: error.as_str(),
            },
            Reason::InvalidToolFile { tool, path } => Self::InvalidToolFile {
                tool: tool.as_str(),
                path: path_to_output_string(path),
            },
            Reason::InvalidHostEnvironment { variable, value } => Self::InvalidHostEnvironment {
                variable: variable.as_str(),
                value: path_to_output_string(value),
            },
            Reason::MissingHostEnvironment(variable) => Self::MissingHostEnvironment { variable: variable.as_str() },
            Reason::RuntimeProfileUnavailable(profile) => Self::RuntimeProfileUnavailable {
                profile: profile.structured_output_source().to_owned(),
            },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "category", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticProjectCommandFailureJson {
    HostIo {
        operation: &'static str,
        error: &'static str,
    },
    Io {
        operation: &'static str,
        path: String,
        error: &'static str,
    },
    MalformedTestCatalog {
        path: String,
        failure: DiagnosticTestProtocolMalformedJson,
    },
    DuplicateTestCatalogEntry {
        path: String,
        identity: String,
    },
    TestCatalogResultMismatch {
        path: String,
        identity: String,
    },
    UnsupportedTestCatalogVersion {
        path: String,
        actual: u32,
        supported: u32,
    },
    TestCatalogCapacityExceeded {
        path: String,
        limit: DiagnosticTestProtocolLimitExceededJson,
    },
    TestHostChanged {
        path: String,
    },
    CurrentExecutable {
        operation: &'static str,
        error: &'static str,
    },
    MissingParent {
        operation: &'static str,
        path: String,
    },
    PathContract {
        operation: &'static str,
        path: String,
        requirement: &'static str,
    },
    Process {
        operation: &'static str,
        program: String,
        native_operation: &'static str,
        failure: DiagnosticProjectProcessFailureJson,
    },
    ProgramEnded {
        program: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        signal: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        exception: Option<u32>,
    },
    ProcessExit {
        operation: &'static str,
        program: String,
        code: Option<i32>,
    },
    CompilerOutputMissing {
        product: String,
        program: String,
        code: Option<i32>,
    },
    CompilerOutputInvalid {
        product: String,
        program: String,
        code: Option<i32>,
        problem: &'static str,
        detail: Option<String>,
    },
    ToolStreamIo {
        operation: &'static str,
        stream: &'static str,
        error: &'static str,
    },
    ToolStreamInvalidUtf8 {
        operation: &'static str,
        stream: &'static str,
        byte_offset: u64,
    },
    Document {
        operation: &'static str,
        path: Option<String>,
        problem: &'static str,
        detail: Option<String>,
    },
    TestExecutionPlan {
        problem: DiagnosticTestExecutionPlanProblemJson,
    },
    TestScheduling {
        reason: &'static str,
        test: String,
    },
    ProfileComparison {
        problem: DiagnosticProfileComparisonProblemJson,
    },
    TestBatchRequest {
        path: String,
        problem: DiagnosticTestBatchProblemJson,
    },
    ProfileValidation {
        path: String,
        problem: DiagnosticProfileValidationProblemJson,
    },
    MessageCatalog {
        path: String,
        problem: DiagnosticMessageCatalogProblemJson,
    },
    MissingTestHostLocation {
        test: String,
    },
    CapacityExceeded {
        operation: &'static str,
    },
    CompilationDiagnosticCapacityExceeded {
        count: u64,
    },
    CompilationDiagnosticCountUnrepresentable,
    Inspection {
        failure: DiagnosticInspectionFailureJson,
    },
}

impl DiagnosticProjectCommandFailureJson {
    pub(in crate::output::diagnostic::json) fn from_failure(
        failure: &bray_diagnostics::DiagnosticProjectCommandFailure,
    ) -> Self {
        use bray_diagnostics::DiagnosticProjectCommandFailure as Failure;

        match failure {
            Failure::HostIo { operation, error } => Self::HostIo {
                operation: operation.as_str(),
                error: error.as_str(),
            },
            Failure::Io { operation, path, error } => Self::Io {
                operation: operation.as_str(),
                path: path_to_output_string(path),
                error: error.as_str(),
            },
            Failure::MalformedTestCatalog { path, failure } => Self::MalformedTestCatalog {
                path: path_to_output_string(path),
                failure: DiagnosticTestProtocolMalformedJson::from_failure(*failure),
            },
            Failure::DuplicateTestCatalogEntry { path, identity } => Self::DuplicateTestCatalogEntry {
                path: path_to_output_string(path),
                identity: identity.as_str().to_owned(),
            },
            Failure::TestCatalogResultMismatch { path, identity } => Self::TestCatalogResultMismatch {
                path: path_to_output_string(path),
                identity: identity.as_str().to_owned(),
            },
            Failure::UnsupportedTestCatalogVersion { path, actual, supported } => Self::UnsupportedTestCatalogVersion {
                path: path_to_output_string(path),
                actual: *actual,
                supported: *supported,
            },
            Failure::TestCatalogCapacityExceeded { path, limit } => Self::TestCatalogCapacityExceeded {
                path: path_to_output_string(path),
                limit: DiagnosticTestProtocolLimitExceededJson::from_limit(*limit),
            },
            Failure::TestHostChanged { path } => Self::TestHostChanged { path: path_to_output_string(path) },
            Failure::CurrentExecutable { operation, error } => Self::CurrentExecutable {
                operation: operation.as_str(),
                error: error.as_str(),
            },
            Failure::MissingParent { operation, path } => Self::MissingParent {
                operation: operation.as_str(),
                path: path_to_output_string(path),
            },
            Failure::PathContract { operation, path, requirement } => Self::PathContract {
                operation: operation.as_str(),
                path: path_to_output_string(path),
                requirement: requirement.as_str(),
            },
            Failure::Process { operation, program, native_operation, failure } => Self::Process {
                operation: operation.as_str(),
                program: path_to_output_string(program),
                native_operation: native_operation.as_str(),
                failure: DiagnosticProjectProcessFailureJson::from_failure(*failure),
            },
            Failure::ProgramEnded { program, termination } => {
                let (signal, exception) = match termination {
                    bray_diagnostics::DiagnosticProcessTermination::Signal(signal) => (Some(*signal), None),
                    bray_diagnostics::DiagnosticProcessTermination::Exception(code) => (None, Some(*code)),
                };

                Self::ProgramEnded {
                    program: path_to_output_string(program),
                    signal,
                    exception,
                }
            }
            Failure::ProcessExit { operation, program, code } => Self::ProcessExit {
                operation: operation.as_str(),
                program: path_to_output_string(program),
                code: *code,
            },
            Failure::ToolStreamIo { operation, stream, error } => Self::ToolStreamIo {
                operation: operation.as_str(),
                stream: diagnostic_tool_stream_key(*stream),
                error: error.as_str(),
            },
            Failure::ToolStreamInvalidUtf8 { operation, stream, byte_offset } => Self::ToolStreamInvalidUtf8 {
                operation: operation.as_str(),
                stream: diagnostic_tool_stream_key(*stream),
                byte_offset: *byte_offset,
            },
            Failure::Document { operation, path, problem, detail } => Self::Document {
                operation: operation.as_str(),
                path: path.as_ref().map(|path| path_to_output_string(path)),
                problem: problem.as_str(),
                detail: detail.as_ref().map(String::from),
            },
            Failure::CompilerOutputMissing { product, program, code } => Self::CompilerOutputMissing {
                product: product.as_str().to_owned(),
                program: path_to_output_string(program),
                code: *code,
            },
            Failure::CompilerOutputInvalid { product, program, code, problem, detail } => Self::CompilerOutputInvalid {
                product: product.as_str().to_owned(),
                program: path_to_output_string(program),
                code: *code,
                problem: problem.as_str(),
                detail: detail.as_ref().map(String::from),
            },
            Failure::TestExecutionPlan(problem) => test_execution_plan_failure_json(problem),
            Failure::TestScheduling(problem) => {
                let (reason, test) = match problem {
                    bray_diagnostics::DiagnosticTestSchedulingProblem::InvocationNotActive(test) => {
                        ("invocation_not_active", test.clone())
                    }
                    bray_diagnostics::DiagnosticTestSchedulingProblem::ResultIdentityMismatch(test) => {
                        ("result_identity_mismatch", test.clone())
                    }
                };

                Self::TestScheduling { reason, test: test.as_str().to_owned() }
            }
            Failure::ProfileComparison(problem) => Self::ProfileComparison {
                problem: DiagnosticProfileComparisonProblemJson::from_problem(problem),
            },
            Failure::TestBatchRequest { path, problem } => Self::TestBatchRequest {
                path: path_to_output_string(path),
                problem: DiagnosticTestBatchProblemJson::from(*problem),
            },
            Failure::ProfileValidation { path, problem } => Self::ProfileValidation {
                path: path_to_output_string(path),
                problem: DiagnosticProfileValidationProblemJson::from_problem(problem),
            },
            Failure::MessageCatalog { path, problem } => Self::MessageCatalog {
                path: path_to_output_string(path),
                problem: DiagnosticMessageCatalogProblemJson::from_problem(problem),
            },
            Failure::MissingTestHostLocation(test) => Self::MissingTestHostLocation { test: test.as_str().to_owned() },
            Failure::CapacityExceeded(operation) => Self::CapacityExceeded { operation: operation.as_str() },
            Failure::CompilationDiagnosticCapacityExceeded { count } => {
                Self::CompilationDiagnosticCapacityExceeded { count: *count }
            }
            Failure::CompilationDiagnosticCountUnrepresentable => Self::CompilationDiagnosticCountUnrepresentable,
            Failure::Inspection(failure) => Self::Inspection {
                failure: DiagnosticInspectionFailureJson::from_failure(failure),
            },
        }
    }
}

const fn diagnostic_tool_stream_key(stream: bray_diagnostics::DiagnosticToolStream) -> &'static str {
    use bray_diagnostics::DiagnosticToolStream as Stream;

    match stream {
        Stream::StandardInput => "standard_input",
        Stream::StandardOutput => "standard_output",
        Stream::StandardError => "standard_error",
    }
}

#[cfg(test)]
mod tests {
    use super::DiagnosticProjectCommandFailureJson;
    use bray_diagnostics::DiagnosticProjectCommandFailure;

    #[test]
    fn test_catalog_entry_failures_preserve_the_path_identity_and_cause_in_json() {
        for (failure, category) in [
            (
                DiagnosticProjectCommandFailure::DuplicateTestCatalogEntry {
                    path: "catalog.braytest".into(),
                    identity: bray_testing::diagnostic_name("sample/tests::checks.works"),
                },
                "duplicate_test_catalog_entry",
            ),
            (
                DiagnosticProjectCommandFailure::TestCatalogResultMismatch {
                    path: "catalog.braytest".into(),
                    identity: bray_testing::diagnostic_name("sample/tests::checks.works"),
                },
                "test_catalog_result_mismatch",
            ),
        ] {
            let json = serde_json::to_value(DiagnosticProjectCommandFailureJson::from_failure(&failure))
                .expect("structured failure encoding");

            assert_eq!(
                json,
                serde_json::json!({"category":category,"path":"catalog.braytest","identity":"sample/tests::checks.works"})
            );
        }
    }
}
