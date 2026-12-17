use std::path::PathBuf;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticExternalToolOperation, DiagnosticId, DiagnosticIoErrorKind,
    DiagnosticKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation, DiagnosticProjectProcessFailure,
    DiagnosticProjectSelectionProblem, DiagnosticToolStream, SeverityKind,
};
use bray_platform::{PlatformError, PlatformErrorKind, PlatformOperation};

use crate::tack::tool::{ToolExecutionError, ToolStream};

pub(crate) fn selection_diagnostics(problem: DiagnosticProjectSelectionProblem) -> DiagnosticBag {
    DiagnosticBag::single(
        Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::ProjectCommandSelectionInvalid,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::project_selection_problem(problem)),
    )
}

pub(crate) fn operation_diagnostics(failure: DiagnosticProjectCommandFailure) -> DiagnosticBag {
    DiagnosticBag::single(failure.diagnostic(DiagnosticId::new(0)))
}

/// Converts a platform failure to its locale-neutral project process category.
pub(crate) fn platform_failure(error: PlatformError) -> DiagnosticProjectProcessFailure {
    match error.kind() {
        PlatformErrorKind::Io(error) => DiagnosticProjectProcessFailure::Io(DiagnosticIoErrorKind::from(error)),
        PlatformErrorKind::InvalidSize => DiagnosticProjectProcessFailure::InvalidSize,
        PlatformErrorKind::ThreadIdentityExhausted => DiagnosticProjectProcessFailure::ThreadIdentityExhausted,
        PlatformErrorKind::EventGenerationExhausted => DiagnosticProjectProcessFailure::EventGenerationExhausted,
        PlatformErrorKind::InvalidEventIdentity => DiagnosticProjectProcessFailure::InvalidEventIdentity,
        PlatformErrorKind::RuntimeThreadAlreadyInitialized => {
            DiagnosticProjectProcessFailure::RuntimeThreadAlreadyInitialized
        }
        PlatformErrorKind::SynchronizationPoisoned => DiagnosticProjectProcessFailure::SynchronizationPoisoned,
        PlatformErrorKind::Unsupported => DiagnosticProjectProcessFailure::Unsupported,
    }
}

pub(crate) fn process_failure(
    operation: DiagnosticProjectOperation,
    program: impl Into<PathBuf>,
    error: PlatformError,
) -> DiagnosticProjectCommandFailure {
    let failure = platform_failure(error);

    DiagnosticProjectCommandFailure::Process {
        operation,
        program: program.into(),
        native_operation: platform_operation(error.operation()),
        failure,
    }
}

pub(crate) fn tool_execution_failure(
    operation: DiagnosticProjectOperation,
    error: ToolExecutionError,
) -> DiagnosticProjectCommandFailure {
    match error {
        ToolExecutionError::Platform { program, error } => process_failure(operation, program, error),
        ToolExecutionError::StreamIo { stream, error } => DiagnosticProjectCommandFailure::ToolStreamIo {
            operation,
            stream: diagnostic_tool_stream(stream),
            error: DiagnosticIoErrorKind::from(error),
        },
        ToolExecutionError::InvalidUtf8 { stream, byte_offset } => {
            DiagnosticProjectCommandFailure::ToolStreamInvalidUtf8 {
                operation,
                stream: diagnostic_tool_stream(stream),
                byte_offset,
            }
        }
        ToolExecutionError::CurrentExecutable(error) => DiagnosticProjectCommandFailure::CurrentExecutable {
            operation: DiagnosticProjectOperation::ToolchainExecutable,
            error: DiagnosticIoErrorKind::from(error),
        },
        ToolExecutionError::ProtocolOutput(error) => DiagnosticProjectCommandFailure::HostIo {
            operation: DiagnosticProjectOperation::LanguageServerProtocolOutput,
            error: DiagnosticIoErrorKind::from(error),
        },
    }
}

const fn diagnostic_tool_stream(stream: ToolStream) -> DiagnosticToolStream {
    match stream {
        ToolStream::StandardOutput => DiagnosticToolStream::StandardOutput,
        ToolStream::StandardError => DiagnosticToolStream::StandardError,
    }
}

const fn platform_operation(operation: PlatformOperation) -> DiagnosticExternalToolOperation {
    match operation {
        PlatformOperation::ThreadSpawn => DiagnosticExternalToolOperation::ThreadSpawn,
        PlatformOperation::ThreadJoin => DiagnosticExternalToolOperation::ThreadJoin,
        PlatformOperation::ThreadRuntimeInitialization => DiagnosticExternalToolOperation::ThreadRuntimeInitialization,
        PlatformOperation::Event => DiagnosticExternalToolOperation::Event,
        PlatformOperation::EventPoll => DiagnosticExternalToolOperation::EventPoll,
        PlatformOperation::EventRegistration => DiagnosticExternalToolOperation::EventRegistration,
        PlatformOperation::VirtualMemory => DiagnosticExternalToolOperation::VirtualMemory,
        PlatformOperation::ProcessSpawn => DiagnosticExternalToolOperation::ProcessSpawn,
        PlatformOperation::ProcessSignal => DiagnosticExternalToolOperation::ProcessSignal,
        PlatformOperation::ProcessWait => DiagnosticExternalToolOperation::ProcessWait,
        PlatformOperation::SocketAddressResolution => DiagnosticExternalToolOperation::SocketAddressResolution,
        PlatformOperation::SocketAddress => DiagnosticExternalToolOperation::SocketAddress,
        PlatformOperation::SocketBind => DiagnosticExternalToolOperation::SocketBind,
        PlatformOperation::SocketConfiguration => DiagnosticExternalToolOperation::SocketConfiguration,
        PlatformOperation::SocketConnect => DiagnosticExternalToolOperation::SocketConnect,
        PlatformOperation::SocketAccept => DiagnosticExternalToolOperation::SocketAccept,
        PlatformOperation::SocketReceive => DiagnosticExternalToolOperation::SocketReceive,
        PlatformOperation::SocketSend => DiagnosticExternalToolOperation::SocketSend,
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation, DiagnosticProjectSelectionProblem,
        DiagnosticToolStream,
    };

    use super::{operation_diagnostics, selection_diagnostics, tool_execution_failure};
    use crate::tack::tool::{ToolExecutionError, ToolStream};

    #[test]
    fn project_command_failures_keep_structured_operation_categories() {
        let selection = selection_diagnostics(DiagnosticProjectSelectionProblem::InvalidPackageIdentity(
            bray_testing::diagnostic_snippet("package"),
        ));

        bray_testing::assert_goal_state_diagnostic_kind(&selection, DiagnosticKind::ProjectCommandSelectionInvalid);

        let defect = operation_diagnostics(DiagnosticProjectCommandFailure::CapacityExceeded(
            DiagnosticProjectOperation::GitClone,
        ));

        bray_testing::assert_goal_state_diagnostic_kind(&defect, DiagnosticKind::ProjectCommandFailed);
    }

    #[test]
    fn tool_execution_failures_keep_the_exact_stream_cause() {
        let failure = tool_execution_failure(
            DiagnosticProjectOperation::CompilerProcess,
            ToolExecutionError::InvalidUtf8 { stream: ToolStream::StandardError, byte_offset: 5 },
        );

        assert_eq!(
            failure,
            DiagnosticProjectCommandFailure::ToolStreamInvalidUtf8 {
                operation: DiagnosticProjectOperation::CompilerProcess,
                stream: DiagnosticToolStream::StandardError,
                byte_offset: 5,
            }
        );
    }
}
