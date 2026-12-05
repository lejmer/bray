use super::super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticName};

impl DiagnosticArg {
    /// Creates the target identity required by a runtime artifact contract.
    pub const fn expected_target_identity(identity: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ExpectedTargetIdentity,
            DiagnosticArgValue::TargetIdentity(identity),
        )
    }

    /// Creates the target identity supplied by a runtime artifact.
    pub const fn actual_target_identity(identity: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ActualTargetIdentity,
            DiagnosticArgValue::TargetIdentity(identity),
        )
    }

    /// Creates an exact target-triple argument.
    pub const fn target_triple(target: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::TargetTriple,
            DiagnosticArgValue::TargetTriple(target),
        )
    }

    /// Creates the target triple required by a diagnostic contract.
    pub const fn expected_target_triple(target: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ExpectedTargetTriple,
            DiagnosticArgValue::TargetTriple(target),
        )
    }

    /// Creates the target triple that conflicted with a diagnostic contract.
    pub const fn actual_target_triple(target: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ActualTargetTriple,
            DiagnosticArgValue::TargetTriple(target),
        )
    }
}
