use super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticName};

impl DiagnosticArg {
    /// Creates an expected package-identity argument.
    pub const fn expected_package_identity(identity: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ExpectedPackageIdentity,
            DiagnosticArgValue::PackageIdentity(identity),
        )
    }

    /// Creates an expected package-product identity argument.
    pub const fn expected_product_identity(identity: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ExpectedProductIdentity,
            DiagnosticArgValue::ProductIdentity(identity),
        )
    }

    /// Creates a selected code generation backend identity argument.
    pub const fn codegen_backend_identity(identity: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::CodegenBackendIdentity,
            DiagnosticArgValue::CodegenBackendIdentity(identity),
        )
    }

    /// Creates a complete selected linker-driver identity argument.
    pub fn linker_driver_identity(identity: crate::DiagnosticLinkerDriverIdentity) -> Self {
        Self::new(
            DiagnosticArgName::LinkerDriverIdentity,
            DiagnosticArgValue::LinkerDriverIdentity(identity),
        )
    }
}
