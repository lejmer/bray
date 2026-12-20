use super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue};

impl DiagnosticArg {
    /// Creates an unavailable dependency subject category argument.
    pub const fn dependency_subject_kind(kind: DiagnosticDependencySubjectKind) -> Self {
        Self::new(
            DiagnosticArgName::DependencySubjectKind,
            DiagnosticArgValue::DependencySubjectKind(kind),
        )
    }
}

/// Locale-neutral dependency subject category retained by await diagnostics.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticDependencySubjectKind {
    Storage,
    StorageAccess,
    BorrowCapability,
    ScopedCapability,
    SelectedImplementation,
    ProductStatic,
    ExactThreadStatic,
    LifecycleObligation,
}

impl DiagnosticDependencySubjectKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Storage => "storage",
            Self::StorageAccess => "storage_access",
            Self::BorrowCapability => "borrow_capability",
            Self::ScopedCapability => "scoped_capability",
            Self::SelectedImplementation => "selected_implementation",
            Self::ProductStatic => "product_static",
            Self::ExactThreadStatic => "exact_thread_static",
            Self::LifecycleObligation => "lifecycle_obligation",
        }
    }
}
