use std::path::PathBuf;

use crate::{
    DiagnosticArtifactDigest, DiagnosticArtifactKind, DiagnosticAssemblySyntaxKind, DiagnosticDebugInformationMode,
    DiagnosticDebugOutputMode, DiagnosticFactRuntimeFailure, DiagnosticIoErrorKind, DiagnosticLinkInputKind,
    DiagnosticLinkedArtifactKind, DiagnosticLinkedProductKind, DiagnosticOutputSink, DiagnosticProductKind,
    DiagnosticProductQueryFailure,
};

/// Locale-neutral identity of one artifact in an emission operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticEmissionArtifact {
    kind: DiagnosticArtifactKind,
    ordinal: u32,
}

impl DiagnosticEmissionArtifact {
    pub const fn new(kind: DiagnosticArtifactKind, ordinal: u32) -> Self {
        Self { kind, ordinal }
    }

    pub const fn kind(self) -> DiagnosticArtifactKind {
        self.kind
    }

    pub const fn ordinal(self) -> u32 {
        self.ordinal
    }
}

/// Locale-neutral exact reason a product emission operation could not complete.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticEmissionFailure {
    Planning(DiagnosticEmissionPlanningFailure),
    PackageInterface(DiagnosticPackageInterfaceFailure),
    Codegen(DiagnosticEmissionCodegenFailure),
    Staging(DiagnosticEmissionStagingFailure),
    /// The published native package index exceeds its supported size.
    NativeIndexSizeLimitExceeded,
    NativeRead {
        path: std::path::PathBuf,
        kind: DiagnosticIoErrorKind,
    },
    LinkPlan(DiagnosticEmissionLinkPlanFailure),
    Evaluation(DiagnosticEmissionEvaluationFailure),
    /// Test-catalog encoding failed before the output could be published.
    TestCatalogCapacityExceeded,
    MissingContribution(DiagnosticEmissionArtifact),
    InvalidContribution(DiagnosticEmissionArtifact),
    Publication(DiagnosticEmissionArtifact),
}

/// Exact planning contract that rejected an emission request.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticEmissionPlanningFailure {
    ProductArtifactMismatch {
        product: DiagnosticProductKind,
        artifact: DiagnosticArtifactKind,
    },
    MissingPackageInterfaceArtifact,
    MissingTestCatalogArtifact,
    UnexpectedPackageInterfaceArtifact,
    PackageInterfaceProductMismatch {
        expected: crate::DiagnosticName,
        actual: crate::DiagnosticName,
    },
    MissingLinkedProduct,
    MultipleLinkedProducts,
    LinkedCompanionRequirementMismatch,
    MissingBackend,
    MissingCodegenUnits,
    UnsupportedBackendTarget(crate::DiagnosticName),
    UnsupportedBackendArtifact(DiagnosticArtifactKind),
    UnsupportedDebugInformation(DiagnosticDebugInformationMode),
    UnsupportedDebugOutput(DiagnosticDebugOutputMode),
    UnsupportedAssemblySyntax(DiagnosticAssemblySyntaxKind),
    InvalidDebugOutput {
        information: DiagnosticDebugInformationMode,
        output: DiagnosticDebugOutputMode,
    },
    MissingRequiredDebugCompanion,
    UnexpectedDebugCompanion,
    MissingLinkableArtifact,
    MissingSerializationArtifact(DiagnosticArtifactKind),
    MissingOutputName(DiagnosticArtifactKind),
    InvalidProductName,
    InvalidGeneratedFileName(DiagnosticArtifactKind),
    MultipleArtifactsForSingleSink,
    MissingExplicitFileName,
    InvalidExplicitFileName,
    ExplicitOutputSuffixMismatch(DiagnosticArtifactKind),
    ManagedProductDestinationRequired,
    ArtifactOrdinalOverflow(DiagnosticArtifactKind),
    OutputCollision(DiagnosticOutputSink),
}

/// Exact package-interface or implementation contract that rejected publication.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticPackageInterfaceFailure {
    Unavailable,
    InvalidCompilationCause {
        reason: DiagnosticInvalidCompilationReason,
        context: Box<[crate::DiagnosticFailureField]>,
        facts: Box<[crate::DiagnosticFailureFact]>,
    },
    SemanticValueStoreCreate,
    SemanticValue(DiagnosticSemanticValueFailure),
    RecoveredPublicSymbol(crate::DiagnosticInterfaceSymbolKind),
    ConstantCallableEvaluation {
        declaration: crate::DiagnosticInterfaceSymbolIdentity,
        cause: DiagnosticEmissionEvaluationFailure,
    },
    ExecutableTemplateEvaluation {
        declaration: crate::DiagnosticInterfaceSymbolIdentity,
        cause: DiagnosticEmissionEvaluationFailure,
    },
    DeclarationDiscoveryFailure {
        cause: DiagnosticEmissionEvaluationFailure,
        cycle: Box<[&'static str]>,
    },
    ImplementationContentTooLarge,
}

/// Exact code-generation or contribution-merge contract that failed.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticEmissionCodegenFailure {
    Request(DiagnosticArtifactDigest),
    Generation(DiagnosticArtifactDigest),
    MergeReadFailed {
        artifact: DiagnosticEmissionArtifact,
        error: DiagnosticIoErrorKind,
    },
    MergeLengthMismatch {
        artifact: DiagnosticEmissionArtifact,
        expected: u64,
        actual: u64,
    },
    MergeDigestMismatch {
        artifact: DiagnosticEmissionArtifact,
        expected: DiagnosticArtifactDigest,
        actual: DiagnosticArtifactDigest,
    },
    MergeInvalidContent(DiagnosticEmissionArtifact),
}

/// Exact staging contract that failed before linking.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticEmissionStagingFailure {
    MissingArtifacts,
    DuplicateContribution(DiagnosticEmissionArtifact),
    MissingContribution(DiagnosticEmissionArtifact),
    InvalidContribution(DiagnosticEmissionArtifact),
    UnexpectedContribution(DiagnosticEmissionArtifact),
    UnsupportedOutput(DiagnosticEmissionArtifact),
    InvalidPath(DiagnosticEmissionArtifact),
}

/// Exact native link-plan contract that rejected the staged product.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticEmissionLinkPlanFailure {
    MissingLinkedProduct,
    MissingLinker,
    UnexpectedLinker,
    DuplicateStagedArtifact(DiagnosticEmissionArtifact),
    MissingStagedArtifact(DiagnosticEmissionArtifact),
    UnexpectedStagedArtifact(DiagnosticEmissionArtifact),
    UnsupportedStagedArtifact(DiagnosticEmissionArtifact),
    DuplicateOutputStaging(DiagnosticEmissionArtifact),
    MissingOutputStaging(DiagnosticEmissionArtifact),
    UnexpectedOutputStaging(DiagnosticEmissionArtifact),
    OutputKindMismatch {
        artifact: DiagnosticEmissionArtifact,
        actual: DiagnosticLinkedArtifactKind,
    },
    InvalidStartupInputKind(DiagnosticLinkInputKind),
    InvalidNativeInputKind(DiagnosticLinkInputKind),
    InvalidTerminationInputKind(DiagnosticLinkInputKind),
    InputOrdinalOverflow,
    OutputOrdinalOverflow,
    InputEmptyPath,
    InputSourceKindMismatch,
    WholeArchiveRequiresArchive,
    OutputEmptyPath,
    MissingInputs,
    DuplicateInput(u32),
    DuplicateSearchPath,
    MissingRuntimeComponent,
    UnexpectedRuntimeComponent,
    RuntimeArtifactMismatch,
    MissingPrimaryOutput,
    MultiplePrimaryOutputs,
    OptionalPrimaryOutput,
    DuplicateOutput(u32),
    OutputPathCollision {
        first: u32,
        second: u32,
    },
    MissingStartupMode,
    UnexpectedStartupMode,
    MissingStartupInput,
    UnexpectedStartupInput(u32),
    MissingDebugCompanion,
    UnexpectedDebugCompanion,
    IncompatibleOutputKind {
        product: DiagnosticLinkedProductKind,
        artifact: DiagnosticLinkedArtifactKind,
    },
    InvalidOutputPath(PathBuf),
}

/// Exact compiler-evaluation failure observed during emission.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticEmissionEvaluationFailure {
    Cancelled,
    Cycle(DiagnosticEvaluationFailureDetail),
    Runtime(DiagnosticFactRuntimeFailure),
    SemanticValueStoreCreate,
    SemanticValue(DiagnosticSemanticValueFailure),
    Binding(DiagnosticBindingFailure),
    MirCapacity,
    /// A semantic query failed with an exact compiler-owned category.
    SemanticQuery(DiagnosticSemanticQueryFailure),
    /// Product specialization or realization violated an exact retained contract.
    Product(DiagnosticProductQueryFailure),
    /// Foreign-boundary construction violated an exact retained contract.
    Foreign(crate::DiagnosticForeignQueryFailure),
}

/// Exact machine-readable detail retained for an evaluation-owned failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticEvaluationFailureDetail {
    reason: &'static str,
    context: Box<[crate::DiagnosticFailureField]>,
}

impl DiagnosticEvaluationFailureDetail {
    /// Creates one exact evaluation failure and its typed machine context.
    pub fn new(reason: &'static str, context: impl Into<Box<[crate::DiagnosticFailureField]>>) -> Self {
        Self { reason, context: context.into() }
    }

    /// Returns the stable machine key for the exact failure.
    pub const fn reason(&self) -> &'static str {
        self.reason
    }

    /// Returns the typed context retained from the leaf failure.
    pub const fn context(&self) -> &[crate::DiagnosticFailureField] {
        &self.context
    }
}

/// Way in which a compilation cannot produce the requested package interface.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInvalidCompilationReason {
    /// The interface exceeds one exact supported capacity.
    Capacity(DiagnosticInterfaceCapacity),
    /// The exported declarations require different runtimes.
    RuntimeIdentityMismatch,
    /// The exported declarations require incompatible runtime interfaces.
    RuntimeAbiMismatch,
    /// The exported declarations require incompatible execution interfaces.
    RuntimeFrameAbiMismatch,
    /// The exported declarations require different target platforms.
    RuntimeTargetMismatch,
    /// The exported declarations require incompatible panic interfaces.
    RuntimePanicAbiMismatch,
    /// The compilation does not build a library.
    CompilationNotLibrary,
    /// The request names a product that is not a library.
    RequestNotLibrary,
    /// The request names a package other than the compiled package.
    PackageMismatch,
}

impl DiagnosticInvalidCompilationReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Capacity(_) => "invalid_compilation_capacity",
            Self::RuntimeIdentityMismatch => "invalid_compilation_runtime_identity_mismatch",
            Self::RuntimeAbiMismatch => "invalid_compilation_runtime_abi_mismatch",
            Self::RuntimeFrameAbiMismatch => "invalid_compilation_runtime_frame_abi_mismatch",
            Self::RuntimeTargetMismatch => "invalid_compilation_runtime_target_mismatch",
            Self::RuntimePanicAbiMismatch => "invalid_compilation_runtime_panic_abi_mismatch",
            Self::CompilationNotLibrary => "invalid_compilation_not_library",
            Self::RequestNotLibrary => "invalid_compilation_request_not_library",
            Self::PackageMismatch => "invalid_compilation_package_mismatch",
        }
    }
}

/// Package-interface quantity whose supported capacity an export exceeded.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceCapacity {
    /// Exported declarations.
    Declarations,
    /// Package dependencies.
    Dependencies,
    /// Nodes of one semantic template.
    SemanticTemplateNodes,
    /// Parameters of one predicate.
    PredicateParameters,
    /// Overload arms of one declaration.
    OverloadArms,
    /// Executable templates of one family.
    ExecutableTemplateFamily,
    /// Executable templates of the interface.
    ExecutableTemplates,
    /// Records of one semantic table.
    SemanticTable(DiagnosticInterfaceSemanticTable),
}

impl DiagnosticInterfaceCapacity {
    /// Returns the stable machine key for this capacity.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Declarations => "declarations",
            Self::Dependencies => "dependencies",
            Self::SemanticTemplateNodes => "semantic_template_node_count",
            Self::PredicateParameters => "predicate_parameter_ordinal",
            Self::OverloadArms => "overload_arm_ordinal",
            Self::ExecutableTemplateFamily => "executable_template_family_size",
            Self::ExecutableTemplates => "executable_template_identity",
            Self::SemanticTable(table) => table.as_str(),
        }
    }
}

/// Semantic table of a package interface.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceSemanticTable {
    GenericSubstitution,
    TraitApplication,
    CallableInstance,
    ImplementationInstance,
    DependencyContract,
    Type,
    ConstantValue,
    ConstantTerm,
    Implementation,
    Coherence,
    TargetDependency,
    AbiDependency,
    RuntimeRequirement,
    Provenance,
}

impl DiagnosticInterfaceSemanticTable {
    /// Returns the stable machine key for this table.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GenericSubstitution => "generic_substitution",
            Self::TraitApplication => "trait_application",
            Self::CallableInstance => "callable_instance",
            Self::ImplementationInstance => "implementation_instance",
            Self::DependencyContract => "dependency_contract",
            Self::Type => "type",
            Self::ConstantValue => "constant_value",
            Self::ConstantTerm => "constant_term",
            Self::Implementation => "implementation",
            Self::Coherence => "coherence",
            Self::TargetDependency => "target_dependency",
            Self::AbiDependency => "abi_dependency",
            Self::RuntimeRequirement => "runtime_requirement",
            Self::Provenance => "provenance",
        }
    }
}

/// Leaf reason of one semantic-query failure.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticSemanticQueryReason {
    /// A semantic query exceeded the capacity of one kind of semantic data.
    CapacityExceeded(DiagnosticSemanticData),
    /// A generic substitution has more parameters than the compiler can number.
    GenericSubstitutionOrdinalOverflow,
    /// The compilation declares more symbols than the compiler can number.
    SymbolCapacityExceeded,
    /// The compilation imports more package interfaces than the compiler can number.
    ImportedInterfaceCapacityExceeded,
}

impl DiagnosticSemanticQueryReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CapacityExceeded(_) => "semantic_query_capacity_exceeded",
            Self::GenericSubstitutionOrdinalOverflow => "generic_substitution_ordinal_overflow",
            Self::SymbolCapacityExceeded => "symbol_capacity_exceeded",
            Self::ImportedInterfaceCapacityExceeded => "imported_query_interface_capacity_exceeded",
        }
    }

    /// Returns the stable machine key of the semantic-query domain this reason belongs to.
    pub const fn category(self) -> &'static str {
        match self {
            Self::CapacityExceeded(_) | Self::GenericSubstitutionOrdinalOverflow => "semantic_query_capacity",
            Self::SymbolCapacityExceeded => "symbol_capacity",
            Self::ImportedInterfaceCapacityExceeded => "imported_query",
        }
    }
}

/// Kind of semantic data whose capacity a semantic query exceeded.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticSemanticData {
    /// Resolved expressions.
    BoundExpression,
    /// Resolved declaration bodies.
    BoundUnit,
    /// Callable signatures.
    CallableSignature,
    /// Constant definitions.
    ConstantDefinition,
    /// Constant terms.
    ConstantTerm,
    /// Declaration records.
    DeclarationRecord,
    /// Execution evidence records.
    ExecutionEvidence,
    /// Generic constraints.
    GenericConstraint,
    /// Generic substitutions.
    GenericSubstitution,
    /// Implementations.
    Implementation,
    /// Implementation candidates.
    ImplementationCandidate,
    /// Implementation comparisons.
    ImplementationComparison,
    /// Implementation using clauses.
    ImplementationUsing,
    /// Imported templates.
    ImportedTemplate,
    /// Iteration protocols.
    IterationProtocol,
    /// Iteration sources.
    IterationSource,
    /// Literal values.
    LiteralValue,
    /// Member names.
    MemberName,
    /// Operation selections.
    OperationSelection,
    /// Overload comparisons.
    OverloadComparison,
    /// Runtime defaults.
    RuntimeDefault,
    /// Source anchors.
    SourceAnchor,
    /// Source snapshots.
    SourceSnapshot,
    /// Symbols.
    Symbol,
    /// Symbol keys.
    SymbolKey,
    /// Symbol lookups.
    SymbolQuery,
    /// Syntax nodes.
    Syntax,
    /// Containing modules.
    ContainingModule,
    /// Trait applications.
    TraitApplication,
    /// Types.
    Type,
    /// Lifecycle members.
    LifecycleMember,
    /// Type surfaces.
    TypeSurface,
    /// Diagnostics.
    Diagnostic,
}

impl DiagnosticSemanticData {
    /// Returns the stable machine key for this data kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BoundExpression => "bound_expression",
            Self::BoundUnit => "bound_unit",
            Self::CallableSignature => "callable_signature",
            Self::ConstantDefinition => "constant_definition",
            Self::ConstantTerm => "constant_term",
            Self::DeclarationRecord => "declaration_record",
            Self::ExecutionEvidence => "execution_evidence",
            Self::GenericConstraint => "generic_constraint",
            Self::GenericSubstitution => "generic_substitution",
            Self::Implementation => "implementation",
            Self::ImplementationCandidate => "implementation_candidate",
            Self::ImplementationComparison => "implementation_comparison",
            Self::ImplementationUsing => "implementation_using",
            Self::ImportedTemplate => "imported_template",
            Self::IterationProtocol => "iteration_protocol",
            Self::IterationSource => "iteration_source",
            Self::LiteralValue => "literal_value",
            Self::MemberName => "member_name",
            Self::OperationSelection => "operation_selection",
            Self::OverloadComparison => "overload_comparison",
            Self::RuntimeDefault => "runtime_default",
            Self::SourceAnchor => "source_anchor",
            Self::SourceSnapshot => "source_snapshot",
            Self::Symbol => "symbol",
            Self::SymbolKey => "symbol_key",
            Self::SymbolQuery => "symbol_query",
            Self::Syntax => "syntax",
            Self::ContainingModule => "containing_module",
            Self::TraitApplication => "trait_application",
            Self::Type => "type",
            Self::LifecycleMember => "lifecycle_member",
            Self::TypeSurface => "type_surface",
            Self::Diagnostic => "diagnostic",
        }
    }
}

/// Exact semantic-query failure retained for product diagnostics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticSemanticQueryFailure {
    reason: DiagnosticSemanticQueryReason,
    context: Box<[crate::DiagnosticFailureField]>,
    facts: Box<[crate::DiagnosticFailureFact]>,
}

impl DiagnosticSemanticQueryFailure {
    /// Creates one semantic-query failure with its leaf reason and typed leaf context.
    pub fn new(
        reason: DiagnosticSemanticQueryReason,
        context: impl Into<Box<[crate::DiagnosticFailureField]>>,
    ) -> Self {
        Self {
            reason,
            context: context.into(),
            facts: Box::new([]),
        }
    }

    /// Returns the leaf reason.
    pub const fn reason(&self) -> DiagnosticSemanticQueryReason {
        self.reason
    }

    /// Returns the ordered locale-neutral fields retained from the leaf failure.
    pub const fn context(&self) -> &[crate::DiagnosticFailureField] {
        &self.context
    }

    /// Returns this failure's stable machine-readable name.
    pub const fn as_str(&self) -> &'static str {
        self.reason.as_str()
    }

    /// Adds the values that the failure message presents.
    #[must_use]
    pub fn with_facts(mut self, facts: impl Into<Box<[crate::DiagnosticFailureFact]>>) -> Self {
        self.facts = facts.into();

        self
    }

    /// Returns the values that the failure message presents.
    pub const fn facts(&self) -> &[crate::DiagnosticFailureFact] {
        &self.facts
    }
}

/// Exact compiler-owned failure observed while binding one source-level program element.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticBindingFailure {
    reason: &'static str,
    context: Box<[crate::DiagnosticFailureField]>,
    semantic_value: Option<DiagnosticSemanticValueFailure>,
}

impl DiagnosticBindingFailure {
    /// Creates one binding failure with its stable reason and typed leaf context.
    pub fn new(reason: &'static str, context: impl Into<Box<[crate::DiagnosticFailureField]>>) -> Self {
        Self {
            reason,
            context: context.into(),
            semantic_value: None,
        }
    }

    /// Creates a binding failure backed by an exact canonical semantic-value failure.
    pub fn semantic_value(failure: DiagnosticSemanticValueFailure) -> Self {
        Self {
            reason: failure.as_str(),
            context: Box::new([]),
            semantic_value: Some(failure),
        }
    }

    /// Returns the ordered locale-neutral fields retained from the binding failure.
    pub const fn context(&self) -> &[crate::DiagnosticFailureField] {
        &self.context
    }

    /// Returns the canonical semantic-value cause when it owns this binding failure.
    pub const fn semantic_value_failure(&self) -> Option<DiagnosticSemanticValueFailure> {
        self.semantic_value
    }
}

/// Exact canonical-value failure that prevented semantic binding.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticSemanticValueFailure {
    CapacityExhausted {
        kind: &'static str,
    },
}

impl DiagnosticEmissionFailure {
    pub const fn category(&self) -> &'static str {
        match self {
            Self::Planning(_) => "planning",
            Self::PackageInterface(_) => "package_interface",
            Self::Codegen(_) => "codegen",
            Self::Staging(_) => "staging",
            Self::NativeIndexSizeLimitExceeded => "native_index",
            Self::NativeRead { .. } => "native_read",
            Self::LinkPlan(_) => "link_plan",
            Self::Evaluation(_) => "evaluation",
            Self::TestCatalogCapacityExceeded => "test_catalog_capacity_exceeded",
            Self::MissingContribution(_) => "missing_contribution",
            Self::InvalidContribution(_) => "invalid_contribution",
            Self::Publication(_) => "publication",
        }
    }

    pub const fn reason(&self) -> &'static str {
        match self {
            Self::Planning(failure) => failure.as_str(),
            Self::PackageInterface(failure) => failure.as_str(),
            Self::Codegen(failure) => failure.as_str(),
            Self::Staging(failure) => failure.as_str(),
            Self::NativeIndexSizeLimitExceeded => "size_limit_exceeded",
            Self::NativeRead { .. } => "read",
            Self::LinkPlan(failure) => failure.as_str(),
            Self::Evaluation(failure) => failure.as_str(),
            Self::TestCatalogCapacityExceeded => "test_catalog_capacity_exceeded",
            Self::MissingContribution(_) => "missing_contribution",
            Self::InvalidContribution(_) => "invalid_contribution",
            Self::Publication(_) => "publication",
        }
    }
}

impl DiagnosticEmissionPlanningFailure {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ProductArtifactMismatch { .. } => "product_artifact_mismatch",
            Self::MissingPackageInterfaceArtifact => "missing_package_interface_artifact",
            Self::MissingTestCatalogArtifact => "missing_test_catalog_artifact",
            Self::UnexpectedPackageInterfaceArtifact => "unexpected_package_interface_artifact",
            Self::PackageInterfaceProductMismatch { .. } => "package_interface_product_mismatch",
            Self::MissingLinkedProduct => "missing_linked_product",
            Self::MultipleLinkedProducts => "multiple_linked_products",
            Self::LinkedCompanionRequirementMismatch => "linked_companion_requirement_mismatch",
            Self::MissingBackend => "missing_backend",
            Self::MissingCodegenUnits => "missing_codegen_units",
            Self::UnsupportedBackendTarget(_) => "unsupported_backend_target",
            Self::UnsupportedBackendArtifact(_) => "unsupported_backend_artifact",
            Self::UnsupportedDebugInformation(_) => "unsupported_debug_information",
            Self::UnsupportedDebugOutput(_) => "unsupported_debug_output",
            Self::UnsupportedAssemblySyntax(_) => "unsupported_assembly_syntax",
            Self::InvalidDebugOutput { .. } => "invalid_debug_output",
            Self::MissingRequiredDebugCompanion => "missing_required_debug_companion",
            Self::UnexpectedDebugCompanion => "unexpected_debug_companion",
            Self::MissingLinkableArtifact => "missing_linkable_artifact",
            Self::MissingSerializationArtifact(_) => "missing_serialization_artifact",
            Self::MissingOutputName(_) => "missing_output_name",
            Self::InvalidProductName => "invalid_product_name",
            Self::InvalidGeneratedFileName(_) => "invalid_generated_file_name",
            Self::MultipleArtifactsForSingleSink => "multiple_artifacts_for_single_sink",
            Self::MissingExplicitFileName => "missing_explicit_file_name",
            Self::InvalidExplicitFileName => "invalid_explicit_file_name",
            Self::ExplicitOutputSuffixMismatch(_) => "explicit_output_suffix_mismatch",
            Self::ManagedProductDestinationRequired => "managed_product_destination_required",
            Self::ArtifactOrdinalOverflow(_) => "artifact_ordinal_overflow",
            Self::OutputCollision(_) => "output_collision",
        }
    }
}

impl DiagnosticPackageInterfaceFailure {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::InvalidCompilationCause { reason, .. } => reason.as_str(),
            Self::SemanticValueStoreCreate => "semantic_value_store_create",
            Self::SemanticValue(_) => "semantic_value",
            Self::RecoveredPublicSymbol(_) => "recovered_public_symbol",
            Self::ConstantCallableEvaluation { .. } => "constant_callable_evaluation",
            Self::ExecutableTemplateEvaluation { .. } => "executable_template_evaluation",
            Self::DeclarationDiscoveryFailure { .. } => "declaration_discovery_failure",
            Self::ImplementationContentTooLarge => "implementation_content_too_large",
        }
    }
}

impl DiagnosticEmissionCodegenFailure {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Request(_) => "request",
            Self::Generation(_) => "generation",
            Self::MergeReadFailed { .. } => "merge_read_failed",
            Self::MergeLengthMismatch { .. } => "merge_length_mismatch",
            Self::MergeDigestMismatch { .. } => "merge_digest_mismatch",
            Self::MergeInvalidContent(_) => "merge_invalid_content",
        }
    }
}

impl DiagnosticEmissionStagingFailure {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::MissingArtifacts => "missing_artifacts",
            Self::DuplicateContribution(_) => "duplicate_contribution",
            Self::MissingContribution(_) => "missing_contribution",
            Self::InvalidContribution(_) => "invalid_contribution",
            Self::UnexpectedContribution(_) => "unexpected_contribution",
            Self::UnsupportedOutput(_) => "unsupported_output",
            Self::InvalidPath(_) => "invalid_path",
        }
    }
}

impl DiagnosticEmissionLinkPlanFailure {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::MissingLinkedProduct => "missing_linked_product",
            Self::MissingLinker => "missing_linker",
            Self::UnexpectedLinker => "unexpected_linker",
            Self::DuplicateStagedArtifact(_) => "duplicate_staged_artifact",
            Self::MissingStagedArtifact(_) => "missing_staged_artifact",
            Self::UnexpectedStagedArtifact(_) => "unexpected_staged_artifact",
            Self::UnsupportedStagedArtifact(_) => "unsupported_staged_artifact",
            Self::DuplicateOutputStaging(_) => "duplicate_output_staging",
            Self::MissingOutputStaging(_) => "missing_output_staging",
            Self::UnexpectedOutputStaging(_) => "unexpected_output_staging",
            Self::OutputKindMismatch { .. } => "output_kind_mismatch",
            Self::InvalidStartupInputKind(_) => "invalid_startup_input_kind",
            Self::InvalidNativeInputKind(_) => "invalid_native_input_kind",
            Self::InvalidTerminationInputKind(_) => "invalid_termination_input_kind",
            Self::InputOrdinalOverflow => "input_ordinal_overflow",
            Self::OutputOrdinalOverflow => "output_ordinal_overflow",
            Self::InputEmptyPath => "input_empty_path",
            Self::InputSourceKindMismatch => "input_source_kind_mismatch",
            Self::WholeArchiveRequiresArchive => "whole_archive_requires_archive",
            Self::OutputEmptyPath => "output_empty_path",
            Self::MissingInputs => "missing_inputs",
            Self::DuplicateInput(_) => "duplicate_input",
            Self::DuplicateSearchPath => "duplicate_search_path",
            Self::MissingRuntimeComponent => "missing_runtime_component",
            Self::UnexpectedRuntimeComponent => "unexpected_runtime_component",
            Self::RuntimeArtifactMismatch => "runtime_artifact_mismatch",
            Self::MissingPrimaryOutput => "missing_primary_output",
            Self::MultiplePrimaryOutputs => "multiple_primary_outputs",
            Self::OptionalPrimaryOutput => "optional_primary_output",
            Self::DuplicateOutput(_) => "duplicate_output",
            Self::OutputPathCollision { .. } => "output_path_collision",
            Self::MissingStartupMode => "missing_startup_mode",
            Self::UnexpectedStartupMode => "unexpected_startup_mode",
            Self::MissingStartupInput => "missing_startup_input",
            Self::UnexpectedStartupInput(_) => "unexpected_startup_input",
            Self::MissingDebugCompanion => "missing_debug_companion",
            Self::UnexpectedDebugCompanion => "unexpected_debug_companion",
            Self::IncompatibleOutputKind { .. } => "incompatible_output_kind",
            Self::InvalidOutputPath(_) => "invalid_output_path",
        }
    }
}

impl DiagnosticEmissionEvaluationFailure {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Cycle(failure) => failure.reason(),
            Self::Runtime(failure) => failure.reason(),
            Self::SemanticValueStoreCreate => "semantic_value_store_create",
            Self::SemanticValue(failure) => failure.as_str(),
            Self::Binding(failure) => failure.as_str(),
            Self::MirCapacity => "mir_capacity_exceeded",
            Self::SemanticQuery(failure) => failure.as_str(),
            Self::Product(failure) => failure.as_str(),
            Self::Foreign(failure) => failure.as_str(),
        }
    }
}

impl DiagnosticBindingFailure {
    pub const fn as_str(&self) -> &'static str {
        self.reason
    }
}

impl DiagnosticSemanticValueFailure {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CapacityExhausted { .. } => "binding_semantic_value_capacity_exhausted",
        }
    }
}
