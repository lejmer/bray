use bray_diagnostics::{DiagnosticBag, DiagnosticResult};

/// The result of one focused checker service operation.
///
/// Completed operations own their structured diagnostics alongside the typed
/// value. Cancellation carries neither diagnostics nor partial results.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckerOutcome<T, Upstream = std::convert::Infallible> {
    /// The operation completed with a typed value and its owned diagnostics.
    Complete(DiagnosticResult<T>),
    /// Cancellation was observed before the operation could complete.
    Cancelled,
    /// The coordinating query layer returned one of its own exact failures.
    UpstreamFailure(Upstream),
}

impl<T, Upstream> CheckerOutcome<T, Upstream> {
    pub(crate) fn from_query_error(error: impl Into<crate::CheckerQueryError<Upstream>>) -> Self {
        match error.into() {
            crate::CheckerQueryError::Cancelled => Self::Cancelled,
            crate::CheckerQueryError::Upstream(error) => Self::UpstreamFailure(error),
        }
    }

    /// Creates a completed checker outcome.
    pub const fn complete(value: T, diagnostics: DiagnosticBag) -> Self {
        Self::Complete(DiagnosticResult::new(value, diagnostics))
    }

    /// Creates a completed checker outcome without diagnostics.
    pub fn without_diagnostics(value: T) -> Self {
        Self::Complete(DiagnosticResult::without_diagnostics(value))
    }

    /// Returns the completed result, or `None` when checking did not complete.
    pub const fn result(&self) -> Option<&DiagnosticResult<T>> {
        match self {
            Self::Complete(result) => Some(result),
            Self::Cancelled | Self::UpstreamFailure(_) => None,
        }
    }

    /// Consumes the outcome into a completed result, or `None` when checking did not complete.
    pub fn into_result(self) -> Option<DiagnosticResult<T>> {
        match self {
            Self::Complete(result) => Some(result),
            Self::Cancelled | Self::UpstreamFailure(_) => None,
        }
    }

    /// Returns whether cancellation prevented completion.
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl<T> CheckerOutcome<T> {
    /// Widens a checker-local outcome to a boundary with an upstream error type.
    pub fn with_upstream<Upstream>(self) -> CheckerOutcome<T, Upstream> {
        match self {
            Self::Complete(result) => CheckerOutcome::Complete(result),
            Self::Cancelled => CheckerOutcome::Cancelled,
            Self::UpstreamFailure(error) => match error {},
        }
    }
}

#[cfg(test)]
mod tests {
        use bray_diagnostics::{Diagnostic, DiagnosticBag, DiagnosticId, DiagnosticKind, SeverityKind};

    use super::CheckerOutcome;

    #[test]
    fn completed_outcomes_keep_typed_values_with_owned_diagnostics() {
        let diagnostic = Diagnostic::new(
            DiagnosticId::new(3),
            DiagnosticKind::DeclarationDuplicateName,
            SeverityKind::Error,
        );

        let result = 4_u32;

        let outcome = CheckerOutcome::<_>::complete(result, DiagnosticBag::single(diagnostic.clone()));

        let Some(completed) = outcome.result() else {
            panic!("completed checker outcomes retain their result");
        };

        assert_eq!(completed.value(), &result);

        assert_eq!(completed.diagnostics().iter().cloned().collect::<Vec<_>>(), [diagnostic]);
    }

    #[test]
    fn cancelled_outcomes_expose_no_partial_result() {
        let outcome = CheckerOutcome::<u32>::Cancelled;

        assert!(outcome.is_cancelled());
        assert_eq!(outcome.into_result(), None);
    }

    #[test]
    fn outcomes_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<CheckerOutcome<u32>>();
    }
}
