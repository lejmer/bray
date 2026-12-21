use super::super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticName};

impl DiagnosticArg {
    /// Creates an exact unsupported native-emission reason argument.
    pub fn unsupported_emission_reason(reason: crate::DiagnosticUnsupportedEmissionReason) -> Self {
        Self::new(
            DiagnosticArgName::UnsupportedEmissionReason,
            DiagnosticArgValue::UnsupportedEmissionReason(reason),
        )
    }

    /// Creates an actual package-identity argument.
    pub const fn actual_package_identity(identity: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ActualPackageIdentity,
            DiagnosticArgValue::PackageIdentity(identity),
        )
    }

    /// Creates an actual package-product identity argument.
    pub const fn actual_product_identity(identity: DiagnosticName) -> Self {
        Self::new(
            DiagnosticArgName::ActualProductIdentity,
            DiagnosticArgValue::ProductIdentity(identity),
        )
    }

    /// Creates an exact native-product preparation failure category.
    pub const fn native_product_failure_kind(kind: DiagnosticNativeProductFailureKind) -> Self {
        Self::new(
            DiagnosticArgName::NativeProductFailureKind,
            DiagnosticArgValue::NativeProductFailureKind(kind),
        )
    }

    /// Creates an exact terminal emission failure category.
    pub const fn emission_failure(failure: crate::DiagnosticEmissionFailure) -> Self {
        Self::new(DiagnosticArgName::EmissionFailure, DiagnosticArgValue::EmissionFailure(failure))
    }

    /// Creates the product category found while planning emission.
    pub const fn actual_product_kind(kind: DiagnosticProductKind) -> Self {
        Self::new(DiagnosticArgName::ActualProductKind, DiagnosticArgValue::ProductKind(kind))
    }
}

/// Locale-neutral language-level product category.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticProductKind {
    Executable,
    Library,
    Test,
}

/// Way in which the selected runtime cannot serve the product.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticRuntimeSelectionReason {
    /// The runtime identity differs from the one the product requires.
    RuntimeIdentityMismatch,
    /// The runtime ABI differs from the one the product requires.
    RuntimeAbiMismatch,
    /// The runtime targets another platform.
    TargetMismatch,
    /// The runtime panic ABI differs from the one the product requires.
    PanicAbiMismatch,
    /// The runtime execution interface differs from the one the product requires.
    FrameAbiMismatch,
    /// The runtime lacks a capability the product requires.
    MissingCapability,
    /// The runtime lacks a role the product requires.
    MissingRole,
}

impl DiagnosticRuntimeSelectionReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RuntimeIdentityMismatch => "runtime_selection_runtime_identity_mismatch",
            Self::RuntimeAbiMismatch => "runtime_selection_runtime_abi_mismatch",
            Self::TargetMismatch => "runtime_selection_target_mismatch",
            Self::PanicAbiMismatch => "runtime_selection_panic_abi_mismatch",
            Self::FrameAbiMismatch => "runtime_selection_frame_abi_mismatch",
            Self::MissingCapability => "runtime_selection_missing_capability",
            Self::MissingRole => "runtime_selection_missing_role",
        }
    }
}

/// Way in which the selected native libraries disagree.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticNativeResolutionReason {
    /// Two artifacts provide different native implementations of one library.
    VariantConflict,
    /// Two libraries disagree about the cleanup of one static declaration.
    StaticConflict,
    /// Distinct static instances share one cleanup ordering key.
    StaticAmbiguousOrder,
    /// A required static instance has no cleanup provider.
    StaticMissing,
    /// Static cleanup dependencies form a cycle.
    StaticLifecycleCycle,
    /// No selected library defines a required native symbol.
    SymbolUnresolved,
    /// More than one selected library defines a required native symbol.
    SymbolDuplicate,
}

impl DiagnosticNativeResolutionReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VariantConflict => "native_variant_conflict",
            Self::StaticConflict => "native_static_conflict",
            Self::StaticAmbiguousOrder => "native_static_ambiguous_order",
            Self::StaticMissing => "native_static_missing",
            Self::StaticLifecycleCycle => "native_static_lifecycle_cycle",
            Self::SymbolUnresolved => "native_symbol_unresolved",
            Self::SymbolDuplicate => "native_symbol_duplicate",
        }
    }
}

/// Way in which a runtime role source function does not fit its role.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticRuntimeRoleSourceReason {
    /// The source signature differs from the role's native ABI.
    Binding,
    /// The source function does not satisfy the role's entry contract.
    Contract,
}

impl DiagnosticRuntimeRoleSourceReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Binding => "codegen_invalid_runtime_role_source_binding",
            Self::Contract => "codegen_invalid_runtime_role_source_contract",
        }
    }
}

/// Exact locale-neutral context retained by one native-product planning failure.
///
/// A failure kind with several causes fixes a typed reason. Every other kind is its own cause and carries no reason.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticNativeProductFailureDetail<Reason = ()> {
    reason: Reason,
    context: Box<[crate::DiagnosticFailureField]>,
    presented_values: Box<[crate::DiagnosticPresentedValue]>,
}

impl<Reason: Copy> DiagnosticNativeProductFailureDetail<Reason> {
    /// Creates one exact failure detail from its leaf reason and typed context.
    pub fn new(reason: Reason, context: impl Into<Box<[crate::DiagnosticFailureField]>>) -> Self {
        Self {
            reason,
            context: context.into(),
            presented_values: Box::new([]),
        }
    }

    /// Returns the leaf reason.
    pub const fn reason(&self) -> Reason {
        self.reason
    }

    /// Returns the complete typed leaf context.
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

/// Exact native link-input failure retained by native product planning.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticNativeLinkInputFailure {
    /// A source or platform native-link requirement could not form a linker input.
    InvalidRequirement {
        /// Exact requested native input name.
        name: crate::DiagnosticSnippet,
        /// Requested native-link category.
        link_kind: crate::DiagnosticNativeLinkKind,
        /// Kind of provider that requested the input.
        provenance_kind: DiagnosticLinkInputProvenanceKind,
        /// Stable provider identity when the provenance names one.
        provenance_identity: Option<crate::DiagnosticName>,
    },
}

/// Kind of provider that requested one native link input.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticLinkInputProvenanceKind {
    /// The product itself.
    Product,
    /// A package dependency.
    Package,
    /// A platform-service provider package.
    PlatformProvider,
    /// The selected target profile.
    TargetProfile,
    /// The selected runtime.
    Runtime,
    /// A dependency of the selected runtime.
    RuntimeDependency,
    /// The host configuration.
    HostConfiguration,
}

impl DiagnosticLinkInputProvenanceKind {
    /// Returns the stable machine key for this provider kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Product => "product",
            Self::Package => "package",
            Self::PlatformProvider => "platform_provider",
            Self::TargetProfile => "target_profile",
            Self::Runtime => "runtime",
            Self::RuntimeDependency => "runtime_dependency",
            Self::HostConfiguration => "host_configuration",
        }
    }
}

impl DiagnosticNativeLinkInputFailure {
    /// Returns the stable machine key for this link-input failure.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidRequirement { .. } => "native_link_input_invalid_requirement",
        }
    }
}

impl DiagnosticProductKind {
    /// Returns the stable machine key for this product category.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Executable => "executable",
            Self::Library => "library",
            Self::Test => "test",
        }
    }
}

/// Locale-neutral reason native product planning could not complete.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticNativeProductFailureKind {
    CodegenBackendNotSelected,
    MissingRuntime,
    MissingStandardLibrary,
    InvalidNativeLinkInput(DiagnosticNativeLinkInputFailure),
    EvaluationCancelled,
    EvaluationCycle(crate::DiagnosticEvaluationFailureDetail),
    EvaluationRuntime(crate::DiagnosticFactRuntimeFailure),
    EvaluationSemanticValueStoreCreate,
    EvaluationSemanticValue(crate::DiagnosticSemanticValueFailure),
    EvaluationBinding(crate::DiagnosticBindingFailure),
    EvaluationSemanticQuery(crate::DiagnosticSemanticQueryFailure),
    /// Product specialization or realization violated an exact retained contract.
    EvaluationProduct(crate::DiagnosticProductQueryFailure),
    /// Foreign-boundary construction violated an exact retained contract.
    EvaluationForeign(crate::DiagnosticForeignQueryFailure),
    CodegenTargetUnsupportedProfile,
    NativeResolution(DiagnosticNativeProductFailureDetail<DiagnosticNativeResolutionReason>),
    RuntimeSelectionIncompatible(DiagnosticNativeProductFailureDetail<DiagnosticRuntimeSelectionReason>),
    RuntimeSelectionMissingRoleOwner(DiagnosticNativeProductFailureDetail),
    RuntimeSelectionMissingCapabilityOwner(DiagnosticNativeProductFailureDetail),
    CodegenBackendUnsupportedTarget,
    CodegenBackendUnbuiltTarget(DiagnosticNativeProductFailureDetail),
    CodegenBackendTargetMachineUnavailable,
    CodegenBackendTargetLimit(DiagnosticNativeProductFailureDetail),
    CodegenBackendUnsupportedArtifact(DiagnosticNativeProductFailureDetail),
    CodegenBackendInvalidConfiguration,
    CodegenBackendInvalidConfigurationDetail(DiagnosticNativeProductFailureDetail),
    CodegenBackendResourceLimit(DiagnosticNativeProductFailureDetail),
    CodegenBackendArtifactContentLimit(DiagnosticNativeProductFailureDetail),
    CodegenBackendLibraryFailure(DiagnosticNativeProductFailureDetail),
    CodegenBackendToolFailure(DiagnosticNativeProductFailureDetail),
    CodegenBackendArtifactConstruction(DiagnosticNativeProductFailureDetail),
    CodegenBackendArtifactRead(DiagnosticNativeProductFailureDetail),
    CodegenBackendUnavailable,
    CodegenMirCapacityExceeded,
    /// Required exact integer representation exceeds the backend limit.
    CodegenExactIntegerCapacity {
        /// Smallest integer width required by the contract expression.
        minimum_bits: u64,
        /// Largest width this compiler implementation can represent.
        maximum_bits: u16,
    },
    CodegenInvalidAbiMapping(Option<DiagnosticNativeProductFailureDetail<DiagnosticRuntimeRoleSourceReason>>),
    CodegenUnsupportedType(DiagnosticNativeProductFailureDetail),
    CodegenLayoutOverflow(DiagnosticNativeProductFailureDetail),
}

impl DiagnosticNativeProductFailureKind {
    /// Returns the stable machine key for this failure category.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::CodegenBackendNotSelected => "codegen_backend_not_selected",
            Self::MissingRuntime => "missing_runtime",
            Self::MissingStandardLibrary => "missing_standard_library",
            Self::InvalidNativeLinkInput(failure) => failure.as_str(),
            Self::EvaluationCancelled => "evaluation_cancelled",
            Self::EvaluationCycle(_) => "evaluation_cycle",
            Self::EvaluationRuntime(failure) => failure.reason(),
            Self::EvaluationSemanticValueStoreCreate => "evaluation_semantic_value_store_create",
            Self::EvaluationSemanticValue(failure) => failure.as_str(),
            Self::EvaluationBinding(failure) => failure.as_str(),
            Self::EvaluationSemanticQuery(failure) => failure.as_str(),
            Self::EvaluationProduct(failure) => failure.as_str(),
            Self::EvaluationForeign(failure) => failure.as_str(),
            Self::CodegenTargetUnsupportedProfile => "codegen_target_unsupported_profile",
            Self::NativeResolution(detail) => detail.reason().as_str(),
            Self::RuntimeSelectionIncompatible(detail) => detail.reason().as_str(),
            Self::RuntimeSelectionMissingRoleOwner(_) => "runtime_selection_missing_role_owner",
            Self::RuntimeSelectionMissingCapabilityOwner(_) => "runtime_selection_missing_capability_owner",
            Self::CodegenBackendUnsupportedTarget => "codegen_backend_unsupported_target",
            Self::CodegenBackendTargetMachineUnavailable => "codegen_backend_target_machine_unavailable",
            Self::CodegenBackendUnbuiltTarget(_) => "codegen_backend_unbuilt_target",
            Self::CodegenBackendTargetLimit(_) => "codegen_backend_target_limit",
            Self::CodegenBackendUnsupportedArtifact(_) => "codegen_backend_unsupported_artifact",
            Self::CodegenBackendInvalidConfigurationDetail(_) => "codegen_backend_invalid_configuration_report",
            Self::CodegenBackendLibraryFailure(_) => "codegen_backend_library_failure",
            Self::CodegenBackendToolFailure(_) => "codegen_backend_tool_failure",
            Self::CodegenBackendArtifactConstruction(_) => "codegen_backend_artifact_construction",
            Self::CodegenBackendArtifactRead(_) => "codegen_backend_artifact_read",
            Self::CodegenBackendInvalidConfiguration => "codegen_backend_invalid_configuration",
            Self::CodegenBackendResourceLimit(_) => "codegen_backend_resource_limit",
            Self::CodegenBackendArtifactContentLimit(_) => "codegen_backend_artifact_content_limit",
            Self::CodegenBackendUnavailable => "codegen_backend_unavailable",
            Self::CodegenUnsupportedType(_) => "codegen_unsupported_type",
            Self::CodegenLayoutOverflow(_) => "codegen_layout_overflow",
            Self::CodegenExactIntegerCapacity { .. } => "codegen_exact_integer_capacity",
            Self::CodegenMirCapacityExceeded => "codegen_mir_capacity_exceeded",
            Self::CodegenInvalidAbiMapping(Some(detail)) => detail.reason().as_str(),
            Self::CodegenInvalidAbiMapping(None) => "codegen_invalid_abi_mapping",
        }
    }
}

impl From<crate::DiagnosticEmissionEvaluationFailure> for DiagnosticNativeProductFailureKind {
    fn from(failure: crate::DiagnosticEmissionEvaluationFailure) -> Self {
        use crate::DiagnosticEmissionEvaluationFailure as Failure;

        match failure {
            Failure::Cancelled => Self::EvaluationCancelled,
            Failure::Cycle(failure) => Self::EvaluationCycle(failure),
            Failure::Runtime(failure) => Self::EvaluationRuntime(failure),
            Failure::SemanticValueStoreCreate => Self::EvaluationSemanticValueStoreCreate,
            Failure::SemanticValue(failure) => Self::EvaluationSemanticValue(failure),
            Failure::Binding(failure) => Self::EvaluationBinding(failure),
            Failure::MirCapacity => Self::CodegenMirCapacityExceeded,
            Failure::SemanticQuery(failure) => Self::EvaluationSemanticQuery(failure),
            Failure::Product(failure) => Self::EvaluationProduct(failure),
            Failure::Foreign(failure) => Self::EvaluationForeign(failure),
        }
    }
}
