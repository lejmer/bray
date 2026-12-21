/// One value retained from a failure that its message presents, named by its meaning.
///
/// A failure keeps the rest of its context as machine-readable fields that only structured output reads.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticPresentedValue {
    /// Exact report from the host or an external library.
    HostReport(crate::DiagnosticForeignText),
    /// Exact report from the native-code generator.
    BackendReport(crate::DiagnosticForeignText),
    /// Observed count, index, size or value that exceeded what the operation supports.
    ActualValue(u128),
    /// Largest value the compiler supports for the requested quantity.
    SupportedLimit(u128),
    /// Size of the source text in bytes.
    SourceBytes(u128),
    /// Product that the request named.
    RequestedProduct(crate::DiagnosticName),
    /// Package of the loaded compilation.
    LoadedPackage(crate::DiagnosticName),
    /// Product category of the loaded compilation.
    LoadedProductKind(crate::DiagnosticProductKind),
    /// Whether the required signature is variadic.
    ExpectedVariadic(bool),
    /// Whether the supplied signature is variadic.
    ActualVariadic(bool),
    /// Whether the required signature receives a panic report context.
    ExpectedPanicReportContext(bool),
    /// Whether the supplied signature receives a panic report context.
    ActualPanicReportContext(bool),
    /// Parameter type identities of the required signature.
    ExpectedParameters(Box<[[u8; 32]]>),
    /// Parameter type identities of the supplied signature.
    ActualParameters(Box<[[u8; 32]]>),
    /// Exact limit that stopped native code generation.
    CodegenLimit(crate::DiagnosticCodegenLimit),
    /// Runtime role that the failure concerns.
    RuntimeRole(crate::DiagnosticRuntimeRole),
    /// Platform-service role in the spelling its binding used.
    PlatformRole(crate::DiagnosticSnippet),
    /// Runtime capability that the failure concerns.
    RuntimeCapability(crate::DiagnosticRuntimeCapability),
    /// Task execution operation whose interface differs.
    FrameOperation(crate::DiagnosticFrameOperation),
    /// Native role that one declaration supplied first.
    FirstRole(DiagnosticSourceRole),
    /// Native role that the same declaration supplied again.
    DuplicateRole(DiagnosticSourceRole),
    /// Exact validation failure of a package interface.
    InterfaceValidation(Box<crate::DiagnosticInterfaceValidationFailure>),
}

/// Native role that a source declaration supplies.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticSourceRole {
    /// Private execution role of the Bray runtime.
    Runtime(crate::DiagnosticRuntimeRole),
    /// Platform-service role in the spelling its binding used.
    Platform(crate::DiagnosticSnippet),
}

impl DiagnosticPresentedValue {
    /// Returns the stable machine-readable name of this value.
    pub const fn key(&self) -> &'static str {
        match self {
            Self::HostReport(_) | Self::BackendReport(_) => "report",
            Self::ActualValue(_) => "actual",
            Self::SupportedLimit(_) => "maximum",
            Self::SourceBytes(_) => "source_byte_count",
            Self::RequestedProduct(_) => "requested_product",
            Self::LoadedPackage(_) => "compilation_package",
            Self::LoadedProductKind(_) => "compilation_product_kind",
            Self::ExpectedVariadic(_) => "expected_variadic",
            Self::ActualVariadic(_) => "actual_variadic",
            Self::ExpectedPanicReportContext(_) => "expected_panic_report_context",
            Self::ActualPanicReportContext(_) => "actual_panic_report_context",
            Self::ExpectedParameters(_) => "expected_parameters",
            Self::ActualParameters(_) => "actual_parameters",
            Self::CodegenLimit(_) => "codegen_limit",
            Self::RuntimeRole(_) => "runtime_role",
            Self::PlatformRole(_) => "platform_role",
            Self::RuntimeCapability(_) => "runtime_capability",
            Self::FrameOperation(_) => "frame_operation",
            Self::FirstRole(_) => "first_role",
            Self::DuplicateRole(_) => "duplicate_role",
            Self::InterfaceValidation(_) => "interface_validation_cause",
        }
    }
}
