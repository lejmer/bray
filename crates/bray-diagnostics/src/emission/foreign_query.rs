/// Leaf reason of one foreign-boundary query failure.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticForeignQueryReason {
    /// A native parameter count exceeds its supported range.
    NumericOverflow,
    /// One declaration supplies both a runtime role and a platform service.
    ConflictingSourceRoles,
    /// One declaration supplies more than one configured native role.
    DuplicateSourceRole,
}

impl DiagnosticForeignQueryReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NumericOverflow => "foreign_query_numeric_overflow",
            Self::ConflictingSourceRoles => "foreign_query_conflicting_source_roles",
            Self::DuplicateSourceRole => "foreign_query_duplicate_source_role",
        }
    }
}

/// Exact locale-neutral foreign-boundary query failure retained for diagnostics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticForeignQueryFailure {
    reason: DiagnosticForeignQueryReason,
    context: Box<[crate::DiagnosticFailureField]>,
    presented_values: Box<[crate::DiagnosticPresentedValue]>,
}

impl DiagnosticForeignQueryFailure {
    pub fn new(reason: DiagnosticForeignQueryReason, context: impl Into<Box<[crate::DiagnosticFailureField]>>) -> Self {
        Self {
            reason,
            context: context.into(),
            presented_values: Box::new([]),
        }
    }

    /// Returns the leaf reason.
    pub const fn reason(&self) -> DiagnosticForeignQueryReason {
        self.reason
    }

    /// Returns this failure category's stable machine-readable name.
    pub const fn as_str(&self) -> &'static str {
        self.reason.as_str()
    }

    /// Returns the exact structured fields retained at the foreign-query boundary.
    pub const fn context(&self) -> &[crate::DiagnosticFailureField] {
        &self.context
    }

    /// Adds the values that the failure message presents.
    #[must_use]
    pub fn with_presented_values(
        mut self,
        presented_values: impl Into<Box<[crate::DiagnosticPresentedValue]>>,
    ) -> Self {
        self.presented_values = presented_values.into();

        self
    }

    /// Returns the values that the failure message presents.
    pub const fn presented_values(&self) -> &[crate::DiagnosticPresentedValue] {
        &self.presented_values
    }
}
