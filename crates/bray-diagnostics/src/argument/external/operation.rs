use super::super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue};

impl DiagnosticArg {
    /// Creates an external-tool operation argument.
    pub const fn external_tool_operation(kind: DiagnosticExternalToolOperation) -> Self {
        Self::new(
            DiagnosticArgName::ExternalToolOperation,
            DiagnosticArgValue::ExternalToolOperation(kind),
        )
    }
}

/// Locale-neutral external-tool operation categories.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticExternalToolOperation {
    ResponseFileWrite,
    ResponseFileRemove,
    ProcessSpawn,
    ProcessSignal,
    ProcessWait,
    StandardInputDelivery,
    StandardOutputPipe,
    StandardErrorPipe,
    StandardOutputCapture,
    StandardErrorCapture,
    StandardOutputReader,
    StandardErrorReader,
}

impl DiagnosticExternalToolOperation {
    /// Returns the stable machine key for this operation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ResponseFileWrite => "response_file_write",
            Self::ResponseFileRemove => "response_file_remove",
            Self::ProcessSpawn => "process_spawn",
            Self::ProcessSignal => "process_signal",
            Self::ProcessWait => "process_wait",
            Self::StandardInputDelivery => "standard_input_delivery",
            Self::StandardOutputPipe => "standard_output_pipe",
            Self::StandardErrorPipe => "standard_error_pipe",
            Self::StandardOutputCapture => "standard_output_capture",
            Self::StandardErrorCapture => "standard_error_capture",
            Self::StandardOutputReader => "standard_output_reader",
            Self::StandardErrorReader => "standard_error_reader",
        }
    }
}
