use crate::DiagnosticIoErrorKind;

/// Specific failure in a declared source generator's closed execution contract.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticProjectGeneratorFailure {
    /// A generator or generated output reference does not exist.
    UnknownReference {
        /// Exact reference.
        name: crate::DiagnosticSnippet,
    },
    /// A tool is absent or is not an executable product for the declared target.
    ToolNotExecutable {
        /// Exact package/product/target selection.
        tool: crate::DiagnosticName,
    },
    /// The tool target does not match the configured execution host.
    ToolTargetMismatch {
        /// Declared target.
        target: crate::DiagnosticName,
        /// Compiler host target, absent when the host has no supported native target.
        host_target: Option<crate::DiagnosticName>,
    },
    /// An environment name or value cannot be passed to a process.
    InvalidEnvironment {
        /// Environment variable name.
        name: crate::DiagnosticSnippet,
    },
    /// Declared outputs overlap or occur more than once.
    OutputCollision {
        /// Conflicting output identity.
        path: crate::DiagnosticSnippet,
    },
    /// An output does not have a portable relative `.bray` identity.
    InvalidOutput {
        /// Supplied output identity.
        path: crate::DiagnosticSnippet,
    },
    /// An executor wrote an output outside the declared inventory.
    UndeclaredOutput {
        /// Supplied output identity.
        path: crate::DiagnosticSnippet,
    },
    /// An executor did not produce a required output.
    MissingOutput {
        /// Declared output identity.
        path: crate::DiagnosticSnippet,
    },
    /// A generated source is not UTF-8.
    NonUtf8Output {
        /// Declared output identity.
        path: crate::DiagnosticSnippet,
        /// Byte offset of the first byte that is not part of valid UTF-8.
        byte_offset: u64,
    },
    /// An input is a link, directory, or other non-regular file.
    InputNotRegular {
        /// Declared input identity.
        path: crate::DiagnosticSnippet,
    },
    /// Reading a declared input failed.
    InputIo {
        /// Declared input identity.
        path: crate::DiagnosticSnippet,
        /// Exact host I/O cause.
        kind: DiagnosticIoErrorKind,
    },
    /// Product, host-tool, and generated-source dependencies form a cycle.
    DependencyCycle,
    /// The caller has not supplied a sandbox executor.
    ExecutorUnavailable,
    /// The host did not supply the exact declared tool artifact.
    ToolUnavailable {
        /// Exact package/product/target selection.
        tool: crate::DiagnosticName,
    },
    /// The operation was cancelled before publication.
    Cancelled,
    /// The executor cannot enforce the required sandbox policy.
    SandboxUnavailable,
    /// The sandbox rejected an attempted access.
    AccessDenied {
        /// Logical resource rejected by the sandbox.
        resource: crate::DiagnosticSnippet,
    },
    /// The generator process failed.
    ExecutionFailed {
        /// Exit code, or absence if terminated by the host.
        code: Option<i32>,
    },
    /// The sandbox executor encountered an I/O failure.
    ExecutorIo {
        /// Exact host I/O cause.
        kind: DiagnosticIoErrorKind,
    },
}
