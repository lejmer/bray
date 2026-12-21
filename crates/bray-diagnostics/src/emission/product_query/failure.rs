/// Leaf reason of one product-query contract failure.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticProductQueryReason {
    /// A storage address cannot determine a generic specialization identity.
    UnsupportedConstantValue,
    /// A source exceeds the supported text size.
    SourceIndex,
    /// An exported declaration cannot receive an external symbol identity.
    ExternalSymbolIdentity,
    /// Test discovery requested a package or product the compilation did not select.
    TestProductMismatch,
    /// The requested native backend is not selected or installed.
    CodegenBackendSelection,
    /// The selected target profile cannot generate native code.
    CodegenTargetUnsupportedProfile,
    /// A package interface needed by the product failed validation.
    InterfaceValidation,
}

impl DiagnosticProductQueryReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedConstantValue => "product_query_unsupported_constant_value",
            Self::SourceIndex => "product_query_source_index",
            Self::ExternalSymbolIdentity => "product_query_external_symbol_identity",
            Self::TestProductMismatch => "product_query_test_product_mismatch",
            Self::CodegenBackendSelection => "product_query_codegen_backend_selection",
            Self::CodegenTargetUnsupportedProfile => "codegen_target_unsupported_profile",
            Self::InterfaceValidation => "product_query_interface_validation",
        }
    }
}

/// Exact locale-neutral product-query contract failure retained for emission diagnostics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticProductQueryFailure {
    reason: DiagnosticProductQueryReason,
    context: Box<[crate::DiagnosticFailureField]>,
    presented_values: Box<[crate::DiagnosticPresentedValue]>,
}

impl DiagnosticProductQueryFailure {
    pub fn new(reason: DiagnosticProductQueryReason, context: impl Into<Box<[crate::DiagnosticFailureField]>>) -> Self {
        Self {
            reason,
            context: context.into(),
            presented_values: Box::new([]),
        }
    }

    /// Returns the leaf reason.
    pub const fn reason(&self) -> DiagnosticProductQueryReason {
        self.reason
    }

    /// Returns this failure category's stable machine-readable name.
    pub const fn as_str(&self) -> &'static str {
        self.reason.as_str()
    }

    /// Returns the exact structured fields retained at the product-query boundary.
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
