use crate::fact::CompilationFactKey;
use bray_profile::{
    CompilationProfileAggregation, CompilationProfileCategory, CompilationProfileMode,
    CompilationProfileOutcome, CompilationProfileSubjectKind, CompilationProfileUnit,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum ProfileOperation {
    CompilationLoad,
    QueryEvaluation,
    SchedulerQueue,
    DependencyWait,
    Lowering,
    CodeGeneration,
    Linking,
    Emission,
    InterfaceExport,
    EmissionCodeGeneration,
    LinkInputStaging,
    EmissionLinking,
    ArtifactPublication,
    NativeRootSelection,
    NativeReachability,
    NativeHostPreparation,
    NativePartitioning,
    NativeMapping,
    NativePlanFinalization,
    InterfaceFragmentDiscovery,
    InterfaceCommit,
    NativePackageAssembly,
}

impl ProfileOperation {
    pub(crate) const COUNT: usize = 22;

    pub(crate) const fn index(self) -> usize {
        self as usize
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::CompilationLoad => "compiler.compilation.load",
            Self::QueryEvaluation => "compiler.query.evaluate",
            Self::SchedulerQueue => "compiler.scheduler.queue",
            Self::DependencyWait => "compiler.query.wait",
            Self::Lowering => "compiler.lower",
            Self::CodeGeneration => "compiler.codegen.generate",
            Self::Linking => "compiler.link",
            Self::Emission => "compiler.emit",
            Self::InterfaceExport => "compiler.interface.export",
            Self::InterfaceFragmentDiscovery => "compiler.interface.fragment",
            Self::InterfaceCommit => "compiler.interface.commit",
            Self::EmissionCodeGeneration => "compiler.emit.codegen",
            Self::LinkInputStaging => "compiler.emit.stage",
            Self::EmissionLinking => "compiler.emit.link",
            Self::ArtifactPublication => "compiler.emit.publish",
            Self::NativeRootSelection => "compiler.native.roots",
            Self::NativeReachability => "compiler.native.reachability",
            Self::NativeHostPreparation => "compiler.native.host",
            Self::NativePartitioning => "compiler.native.partition",
            Self::NativeMapping => "compiler.native.mapping",
            Self::NativePlanFinalization => "compiler.native.finalize",
            Self::NativePackageAssembly => "compiler.emit.native.assemble",
        }
    }

    pub(crate) const fn id(self) -> u16 {
        match self {
            Self::CompilationLoad => 1,
            Self::QueryEvaluation => 2,
            Self::SchedulerQueue => 3,
            Self::DependencyWait => 4,
            Self::Lowering => 5,
            Self::CodeGeneration => 6,
            Self::Linking => 7,
            Self::Emission => 8,
            Self::InterfaceExport => 9,
            Self::InterfaceFragmentDiscovery => 20,
            Self::InterfaceCommit => 21,
            Self::EmissionCodeGeneration => 10,
            Self::LinkInputStaging => 11,
            Self::EmissionLinking => 12,
            Self::ArtifactPublication => 13,
            Self::NativeRootSelection => 14,
            Self::NativeReachability => 15,
            Self::NativeHostPreparation => 16,
            Self::NativePartitioning => 17,
            Self::NativeMapping => 18,
            Self::NativePlanFinalization => 19,
            Self::NativePackageAssembly => 22,
        }
    }

    pub(crate) const fn category(self) -> CompilationProfileCategory {
        match self {
            Self::SchedulerQueue | Self::DependencyWait => CompilationProfileCategory::Wait,
            Self::Linking => CompilationProfileCategory::External,
            Self::CompilationLoad
            | Self::QueryEvaluation
            | Self::Lowering
            | Self::CodeGeneration
            | Self::Emission
            | Self::InterfaceExport
            | Self::InterfaceFragmentDiscovery
            | Self::InterfaceCommit
            | Self::EmissionCodeGeneration
            | Self::LinkInputStaging
            | Self::EmissionLinking
            | Self::ArtifactPublication
            | Self::NativeRootSelection
            | Self::NativeReachability
            | Self::NativeHostPreparation
            | Self::NativePartitioning
            | Self::NativeMapping
            | Self::NativePlanFinalization
            | Self::NativePackageAssembly => CompilationProfileCategory::Work,
        }
    }

    pub(crate) const fn allowed_subjects(self) -> &'static [CompilationProfileSubjectKind] {
        use CompilationProfileSubjectKind::{
            Artifact, CodegenUnit, Compilation, Product, SemanticUnit,
        };

        match self {
            Self::CompilationLoad => &[Compilation],
            Self::QueryEvaluation | Self::DependencyWait => &[
                Compilation,
                CompilationProfileSubjectKind::SourceUnit,
                SemanticUnit,
                CodegenUnit,
                Product,
            ],
            Self::SchedulerQueue => &[Compilation],
            Self::Lowering => &[SemanticUnit],
            Self::CodeGeneration => &[CodegenUnit],
            Self::Linking
            | Self::InterfaceExport
            | Self::InterfaceFragmentDiscovery
            | Self::InterfaceCommit
            | Self::EmissionCodeGeneration
            | Self::EmissionLinking
            | Self::NativeRootSelection
            | Self::NativeReachability
            | Self::NativeHostPreparation
            | Self::NativePartitioning
            | Self::NativeMapping
            | Self::NativePlanFinalization
            | Self::NativePackageAssembly => &[Product],
            Self::Emission | Self::LinkInputStaging | Self::ArtifactPublication => {
                &[Product, Artifact]
            }
        }
    }

    pub(crate) const fn all() -> [Self; Self::COUNT] {
        [
            Self::CompilationLoad,
            Self::QueryEvaluation,
            Self::SchedulerQueue,
            Self::DependencyWait,
            Self::Lowering,
            Self::CodeGeneration,
            Self::Linking,
            Self::Emission,
            Self::InterfaceExport,
            Self::EmissionCodeGeneration,
            Self::LinkInputStaging,
            Self::EmissionLinking,
            Self::ArtifactPublication,
            Self::NativeRootSelection,
            Self::NativeReachability,
            Self::NativeHostPreparation,
            Self::NativePartitioning,
            Self::NativeMapping,
            Self::NativePlanFinalization,
            Self::InterfaceFragmentDiscovery,
            Self::InterfaceCommit,
            Self::NativePackageAssembly,
        ]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum ProfileMetricKind {
    SourceUnits,
    SourceBytes,
    SyntaxTokens,
    Declarations,
    BoundUnits,
    CheckedBodies,
    MirUnits,
    MirBlocks,
    MirOperations,
    ConcreteInstances,
    CodegenUnits,
    InterfaceSections,
    InterfaceBytes,
    LinkInputs,
    RuntimeNativeUnits,
    RuntimeNativeBytes,
    OptimizationModules,
    OptimizationProcessedModules,
    OptimizationInputBytes,
    OptimizationWorkers,
    OptimizationPreservationRoots,
    OptimizationImportedFunctions,
    OptimizationImportedData,
    OptimizationEliminatedFunctions,
    OptimizationEliminatedData,
    OptimizationEliminatedBytes,
    OptimizationCacheHits,
    OptimizationCacheMisses,
    OptimizationCacheWrites,
    OptimizationReusedPartitions,
    OptimizationPeakResidentBytes,
    OptimizationActiveWorkers,
    EmittedArtifacts,
    EmittedBytes,
    SchedulerHelpers,
}

impl ProfileMetricKind {
    pub(crate) const COUNT: usize = 35;

    pub(crate) const fn index(self) -> usize {
        self as usize
    }

    pub(crate) const fn descriptor(self) -> (&'static str, CompilationProfileUnit) {
        match self {
            Self::SourceUnits => ("compiler.source.units", CompilationProfileUnit::Count),
            Self::SourceBytes => ("compiler.source.bytes", CompilationProfileUnit::Bytes),
            Self::SyntaxTokens => ("compiler.syntax.tokens", CompilationProfileUnit::Count),
            Self::Declarations => ("compiler.declarations", CompilationProfileUnit::Count),
            Self::BoundUnits => ("compiler.bound.units", CompilationProfileUnit::Count),
            Self::CheckedBodies => ("compiler.checked.bodies", CompilationProfileUnit::Count),
            Self::MirUnits => ("compiler.mir.units", CompilationProfileUnit::Count),
            Self::MirBlocks => ("compiler.mir.blocks", CompilationProfileUnit::Count),
            Self::MirOperations => ("compiler.mir.operations", CompilationProfileUnit::Count),
            Self::ConcreteInstances => {
                ("compiler.codegen.instances", CompilationProfileUnit::Count)
            }
            Self::CodegenUnits => ("compiler.codegen.units", CompilationProfileUnit::Count),
            Self::InterfaceSections => {
                ("compiler.interface.sections", CompilationProfileUnit::Count)
            }
            Self::InterfaceBytes => ("compiler.interface.bytes", CompilationProfileUnit::Bytes),
            Self::LinkInputs => ("compiler.link.inputs", CompilationProfileUnit::Count),
            Self::RuntimeNativeUnits => (
                "compiler.runtime.native_units",
                CompilationProfileUnit::Count,
            ),
            Self::RuntimeNativeBytes => (
                "compiler.runtime.native_bytes",
                CompilationProfileUnit::Bytes,
            ),
            Self::OptimizationModules => (
                "compiler.optimization.modules",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationProcessedModules => (
                "compiler.optimization.processed_modules",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationInputBytes => (
                "compiler.optimization.input_bytes",
                CompilationProfileUnit::Bytes,
            ),
            Self::OptimizationWorkers => (
                "compiler.optimization.workers",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationPreservationRoots => (
                "compiler.optimization.preservation_roots",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationImportedFunctions => (
                "compiler.optimization.imported_functions",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationImportedData => (
                "compiler.optimization.imported_data",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationEliminatedFunctions => (
                "compiler.optimization.eliminated_functions",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationEliminatedData => (
                "compiler.optimization.eliminated_data",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationEliminatedBytes => (
                "compiler.optimization.eliminated_bytes",
                CompilationProfileUnit::Bytes,
            ),
            Self::OptimizationCacheHits => (
                "compiler.optimization.cache_hits",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationCacheMisses => (
                "compiler.optimization.cache_misses",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationCacheWrites => (
                "compiler.optimization.cache_writes",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationReusedPartitions => (
                "compiler.optimization.reused_partitions",
                CompilationProfileUnit::Count,
            ),
            Self::OptimizationPeakResidentBytes => (
                "compiler.optimization.peak_resident_bytes",
                CompilationProfileUnit::Bytes,
            ),
            Self::OptimizationActiveWorkers => (
                "compiler.optimization.active_workers",
                CompilationProfileUnit::Count,
            ),
            Self::EmittedArtifacts => ("compiler.emitted.artifacts", CompilationProfileUnit::Count),
            Self::EmittedBytes => ("compiler.emitted.bytes", CompilationProfileUnit::Bytes),
            Self::SchedulerHelpers => ("compiler.scheduler.helpers", CompilationProfileUnit::Count),
        }
    }

    pub(crate) const fn aggregation(self) -> CompilationProfileAggregation {
        match self {
            Self::OptimizationPeakResidentBytes | Self::OptimizationActiveWorkers => {
                CompilationProfileAggregation::Maximum
            }
            _ => CompilationProfileAggregation::Sum,
        }
    }

    pub(crate) fn merge(self, current: u64, observed: u64) -> u64 {
        match self {
            Self::OptimizationPeakResidentBytes | Self::OptimizationActiveWorkers => {
                current.max(observed)
            }
            _ => current.saturating_add(observed),
        }
    }

    pub(crate) const fn id(self) -> u16 {
        match self {
            Self::SourceUnits => 2_000,
            Self::SourceBytes => 2_001,
            Self::SyntaxTokens => 2_002,
            Self::Declarations => 2_003,
            Self::BoundUnits => 2_004,
            Self::CheckedBodies => 2_005,
            Self::MirUnits => 2_006,
            Self::MirBlocks => 2_007,
            Self::MirOperations => 2_008,
            Self::ConcreteInstances => 2_009,
            Self::CodegenUnits => 2_010,
            Self::InterfaceSections => 2_011,
            Self::InterfaceBytes => 2_012,
            Self::LinkInputs => 2_013,
            Self::RuntimeNativeUnits => 2_016,
            Self::RuntimeNativeBytes => 2_017,
            Self::OptimizationModules => 2_018,
            Self::OptimizationProcessedModules => 2_033,
            Self::OptimizationInputBytes => 2_019,
            Self::OptimizationWorkers => 2_020,
            Self::OptimizationPreservationRoots => 2_021,
            Self::OptimizationImportedFunctions => 2_022,
            Self::OptimizationImportedData => 2_023,
            Self::OptimizationEliminatedFunctions => 2_024,
            Self::OptimizationEliminatedData => 2_025,
            Self::OptimizationEliminatedBytes => 2_026,
            Self::OptimizationCacheHits => 2_027,
            Self::OptimizationCacheMisses => 2_028,
            Self::OptimizationCacheWrites => 2_029,
            Self::OptimizationReusedPartitions => 2_030,
            Self::OptimizationPeakResidentBytes => 2_031,
            Self::OptimizationActiveWorkers => 2_032,
            Self::EmittedArtifacts => 2_014,
            Self::EmittedBytes => 2_015,
            Self::SchedulerHelpers => 2_034,
        }
    }

    pub(crate) const fn allowed_subjects(self) -> &'static [CompilationProfileSubjectKind] {
        use CompilationProfileSubjectKind::{
            Artifact, CodegenUnit, Compilation, Product, SemanticUnit, SourceUnit,
        };

        match self {
            Self::SourceUnits | Self::SourceBytes | Self::SyntaxTokens => &[SourceUnit],
            Self::Declarations => &[Compilation, SourceUnit],
            Self::SchedulerHelpers => &[Compilation],
            Self::BoundUnits
            | Self::CheckedBodies
            | Self::MirUnits
            | Self::MirBlocks
            | Self::MirOperations => &[SemanticUnit],
            Self::ConcreteInstances | Self::CodegenUnits => &[CodegenUnit],
            Self::InterfaceSections
            | Self::InterfaceBytes
            | Self::LinkInputs
            | Self::RuntimeNativeUnits
            | Self::RuntimeNativeBytes
            | Self::OptimizationModules
            | Self::OptimizationProcessedModules
            | Self::OptimizationInputBytes
            | Self::OptimizationWorkers
            | Self::OptimizationPreservationRoots
            | Self::OptimizationImportedFunctions
            | Self::OptimizationImportedData
            | Self::OptimizationEliminatedFunctions
            | Self::OptimizationEliminatedData
            | Self::OptimizationEliminatedBytes
            | Self::OptimizationCacheHits
            | Self::OptimizationCacheMisses
            | Self::OptimizationCacheWrites
            | Self::OptimizationReusedPartitions
            | Self::OptimizationPeakResidentBytes
            | Self::OptimizationActiveWorkers => &[Product],
            Self::EmittedArtifacts | Self::EmittedBytes => &[Product, Artifact],
        }
    }

    pub(crate) const fn all() -> [Self; Self::COUNT] {
        [
            Self::SourceUnits,
            Self::SourceBytes,
            Self::SyntaxTokens,
            Self::Declarations,
            Self::BoundUnits,
            Self::CheckedBodies,
            Self::MirUnits,
            Self::MirBlocks,
            Self::MirOperations,
            Self::ConcreteInstances,
            Self::CodegenUnits,
            Self::InterfaceSections,
            Self::InterfaceBytes,
            Self::LinkInputs,
            Self::RuntimeNativeUnits,
            Self::RuntimeNativeBytes,
            Self::OptimizationModules,
            Self::OptimizationProcessedModules,
            Self::OptimizationInputBytes,
            Self::OptimizationWorkers,
            Self::OptimizationPreservationRoots,
            Self::OptimizationImportedFunctions,
            Self::OptimizationImportedData,
            Self::OptimizationEliminatedFunctions,
            Self::OptimizationEliminatedData,
            Self::OptimizationEliminatedBytes,
            Self::OptimizationCacheHits,
            Self::OptimizationCacheMisses,
            Self::OptimizationCacheWrites,
            Self::OptimizationReusedPartitions,
            Self::OptimizationPeakResidentBytes,
            Self::OptimizationActiveWorkers,
            Self::EmittedArtifacts,
            Self::EmittedBytes,
            Self::SchedulerHelpers,
        ]
    }
}

macro_rules! define_profile_query_kinds {
    ($( $variant:ident = $id:literal => $name:literal, )+) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(u8)]
        pub(crate) enum ProfileQueryKind {
            $( $variant, )+
        }

        impl ProfileQueryKind {
            pub(crate) const COUNT: usize = [$( Self::$variant, )+].len();

            pub(crate) const fn index(self) -> usize {
                self as usize
            }

            pub(crate) const fn all() -> [Self; Self::COUNT] {
                [$( Self::$variant, )+]
            }

            pub(crate) const fn name(self) -> &'static str {
                match self {
                    $( Self::$variant => $name, )+
                }
            }

            pub(crate) const fn id(self) -> u16 {
                match self {
                    $( Self::$variant => $id, )+
                }
            }
        }
    };
}

define_profile_query_kinds! {
    TargetValidity = 1001 => "target_validity",
    ModuleContributionGate = 1002 => "module_contribution_gate",
    CallableTypeDirectives = 1003 => "callable_type_directives",
    BoundUnit = 1006 => "bound_unit",
    CheckDiagnostics = 1007 => "check_diagnostics",
    ConstantInstance = 1011 => "constant_instance",
    ConstantCall = 1012 => "constant_call",
    ConstantCallCycle = 1013 => "constant_call_cycle",
    CheckedControlFlow = 1014 => "checked_control_flow",
    CheckedPatterns = 1017 => "checked_patterns",
    StoragePlan = 1019 => "storage_plan",
    MemoryOperations = 1024 => "memory_operations",
    CheckedBodyBehavior = 1027 => "checked_body_behavior",
    LoweredUnit = 1028 => "lowered_unit",
    CodegenArtifact = 1029 => "codegen_artifact",
    NativeProduct = 1030 => "native_product",
    DeclaredValueTypeTemplates = 1031 => "declared_value_type_templates",
    ExpressionSemantics = 1032 => "expression_semantics",
    ProvisionalExpressionSemantics = 1033 => "provisional_expression_semantics",
    SymbolicConstantTerm = 1034 => "symbolic_constant_term",
    DeclarationChunk = 1035 => "declaration_chunk",
    DeclarationTable = 1036 => "declaration_table",
    ProductSourceGraph = 1037 => "product_source_graph",
    ProductSemantics = 1038 => "product_semantics",
    TestDiscovery = 1039 => "test_discovery",
    DiscoverySymbolGraph = 1040 => "discovery_symbol_graph",
    DependencyInterface = 1041 => "dependency_interface",
    DependencyImplementation = 1042 => "dependency_implementation",
    ImportedDiagnostics = 1043 => "imported_diagnostics",
    ImplementationHeaderIndex = 1044 => "implementation_header_index",
    ImplementationCandidateSet = 1045 => "implementation_candidate_set",
    TraitImplementationConformance = 1046 => "trait_implementation_conformance",
    GenericConstraintSatisfaction = 1047 => "generic_constraint_satisfaction",
    ImplementationSelection = 1048 => "implementation_selection",
    IterationSource = 1049 => "iteration_source",
    ImportedSemanticGraph = 1051 => "imported_semantic_graph",
    ImportedSemanticRecord = 1052 => "imported_semantic_record",
    ImportedConstantCallableBody = 1053 => "imported_constant_callable_body",
    ImportedExecutableTemplate = 1054 => "imported_executable_template",
    ImplementationParticipation = 1055 => "implementation_participation",
    ImplementationCoherence = 1056 => "implementation_coherence",
    CallableOverloadValidation = 1057 => "callable_overload_validation",
    ForeignCallableContract = 1058 => "foreign_callable_contract",
    ForeignCallableValidation = 1059 => "foreign_callable_validation",
    TypeAssociatedSurface = 1060 => "type_associated_surface",
    DeclaredTypeRepresentation = 1061 => "declared_type_representation",
    TypeAssociatedImplementationIndex = 1062 => "type_associated_implementation_index",
    ImportedSymbolSkeleton = 1063 => "imported_symbol_skeleton",
    PackageInterfaceExportBundle = 1064 => "package_interface_export_bundle",
    SemanticDiagnostics = 1066 => "semantic_diagnostics",
    SourceUnitSyntax = 1067 => "source_unit_syntax",
    SourceReferenceIndex = 1068 => "source_reference_index",
    SymbolGraph = 1069 => "symbol_graph",
    Symbol = 1070 => "symbol",
    SyntaxTree = 1071 => "syntax_tree",
    ForeignStaticContract = 1072 => "foreign_static_contract",
    BodySemantics = 1073 => "body_semantics",
    ExecutionCandidates = 1074 => "execution_candidates",
    CertifiedExecution = 1075 => "certified_execution",
    DeclaredUnits = 1076 => "declared_units",
    OptimizedMir = 1077 => "optimized_mir",
    SourceOutputUnit = 1078 => "source_output_unit",
    ExecutionGuaranteeDiagnostics = 1079 => "execution_guarantee_diagnostics",
    ImportedStandardLibraryRecognition = 1080 => "imported_standard_library_recognition",
    UnwindCandidate = 1081 => "unwind_candidate",
    UnwindBehavior = 1082 => "unwind_behavior",
    SelectedBodyBehavior = 1083 => "selected_body_behavior",
    PreparedBodyAnalysis = 1084 => "prepared_body_analysis",
    ResultDependencyComponent = 1085 => "result_dependency_component",
    GeneratedLifecycle = 1086 => "generated_lifecycle",
    CleanupCompletion = 1087 => "cleanup_completion",
    DestructionBody = 1088 => "destruction_body",
    ConstantBodyTemplate = 1089 => "constant_body_template",
}

impl ProfileQueryKind {
    pub(crate) const fn completed_unit_metric(self) -> Option<ProfileMetricKind> {
        match self {
            Self::BoundUnit => Some(ProfileMetricKind::BoundUnits),
            Self::CheckedBodyBehavior => Some(ProfileMetricKind::CheckedBodies),
            _ => None,
        }
    }

    pub(crate) const fn from_key(key: &CompilationFactKey) -> Self {
        match key {
            CompilationFactKey::TargetValidity(_) => Self::TargetValidity,
            CompilationFactKey::ModuleContributionGate(_) => Self::ModuleContributionGate,
            CompilationFactKey::CallableTypeDirectives(_) => Self::CallableTypeDirectives,
            CompilationFactKey::BoundUnit(_) => Self::BoundUnit,
            CompilationFactKey::CheckDiagnostics => Self::CheckDiagnostics,
            CompilationFactKey::DeclaredUnits => Self::DeclaredUnits,
            CompilationFactKey::ConstantInstance(_) => Self::ConstantInstance,
            CompilationFactKey::ConstantCall(_) => Self::ConstantCall,
            CompilationFactKey::ConstantBodyTemplate(_) => Self::ConstantBodyTemplate,
            CompilationFactKey::ConstantCallCycle(_) => Self::ConstantCallCycle,
            CompilationFactKey::CheckedControlFlow(_) => Self::CheckedControlFlow,
            CompilationFactKey::CheckedPatterns(_) => Self::CheckedPatterns,
            CompilationFactKey::StoragePlan(_) => Self::StoragePlan,
            CompilationFactKey::MemoryOperations(_) => Self::MemoryOperations,
            CompilationFactKey::UnwindCandidate(_) => Self::UnwindCandidate,
            CompilationFactKey::UnwindBehavior(_) => Self::UnwindBehavior,
            CompilationFactKey::ExecutionCandidates(_) => Self::ExecutionCandidates,
            CompilationFactKey::CertifiedExecution(_) => Self::CertifiedExecution,
            CompilationFactKey::CleanupCompletion(_) => Self::CleanupCompletion,
            CompilationFactKey::SelectedBodyBehavior(_) => Self::SelectedBodyBehavior,
            CompilationFactKey::PreparedBodyAnalysis(_) => Self::PreparedBodyAnalysis,
            CompilationFactKey::ResultDependencyComponent(_) => Self::ResultDependencyComponent,
            CompilationFactKey::BodySemantics(_) => Self::BodySemantics,
            CompilationFactKey::CheckedBodyBehavior(_) => Self::CheckedBodyBehavior,
            CompilationFactKey::LoweredUnit(_) => Self::LoweredUnit,
            CompilationFactKey::SourceOutputUnit(_) => Self::SourceOutputUnit,
            CompilationFactKey::CodegenArtifact(_) => Self::CodegenArtifact,
            CompilationFactKey::OptimizedMir(_) => Self::OptimizedMir,
            CompilationFactKey::GeneratedLifecycle(..) => Self::GeneratedLifecycle,
            CompilationFactKey::DestructionBody(..) => Self::DestructionBody,
            CompilationFactKey::NativeProduct(_) => Self::NativeProduct,
            CompilationFactKey::DeclaredValueTypeTemplates(_) => Self::DeclaredValueTypeTemplates,
            CompilationFactKey::ExpressionSemantics(_) => Self::ExpressionSemantics,
            CompilationFactKey::ProvisionalExpressionSemantics(_) => {
                Self::ProvisionalExpressionSemantics
            }
            CompilationFactKey::SymbolicConstantTerm(_) => Self::SymbolicConstantTerm,
            CompilationFactKey::DeclarationChunk(_) => Self::DeclarationChunk,
            CompilationFactKey::DeclarationTable => Self::DeclarationTable,
            CompilationFactKey::ProductSourceGraph => Self::ProductSourceGraph,
            CompilationFactKey::ProductSemantics => Self::ProductSemantics,
            CompilationFactKey::TestDiscovery(_) => Self::TestDiscovery,
            CompilationFactKey::DiscoverySymbolGraph => Self::DiscoverySymbolGraph,
            CompilationFactKey::DependencyInterface(_) => Self::DependencyInterface,
            CompilationFactKey::DependencyImplementation(_) => Self::DependencyImplementation,
            CompilationFactKey::ImportedDiagnostics => Self::ImportedDiagnostics,
            CompilationFactKey::ImplementationHeaderIndex => Self::ImplementationHeaderIndex,
            CompilationFactKey::ImplementationCandidateSet(_) => Self::ImplementationCandidateSet,
            CompilationFactKey::TraitImplementationConformance(_) => {
                Self::TraitImplementationConformance
            }
            CompilationFactKey::GenericConstraintSatisfaction(_) => {
                Self::GenericConstraintSatisfaction
            }
            CompilationFactKey::ImplementationSelection(_) => Self::ImplementationSelection,
            CompilationFactKey::IterationSource(_) => Self::IterationSource,
            CompilationFactKey::ImportedSemanticGraph(_) => Self::ImportedSemanticGraph,
            CompilationFactKey::ImportedSemanticRecord(_) => Self::ImportedSemanticRecord,
            CompilationFactKey::ImportedConstantCallableBody(_) => {
                Self::ImportedConstantCallableBody
            }
            CompilationFactKey::ImportedExecutableTemplate(_) => Self::ImportedExecutableTemplate,
            CompilationFactKey::ImplementationParticipation(_) => Self::ImplementationParticipation,
            CompilationFactKey::ImplementationCoherence => Self::ImplementationCoherence,
            CompilationFactKey::CallableOverloadValidation => Self::CallableOverloadValidation,
            CompilationFactKey::ForeignCallableContract(_) => Self::ForeignCallableContract,
            CompilationFactKey::ForeignStaticContract(_) => Self::ForeignStaticContract,
            CompilationFactKey::ForeignCallableValidation => Self::ForeignCallableValidation,
            CompilationFactKey::TypeAssociatedSurface(_) => Self::TypeAssociatedSurface,
            CompilationFactKey::DeclaredTypeRepresentation(_) => Self::DeclaredTypeRepresentation,
            CompilationFactKey::TypeAssociatedImplementationIndex => {
                Self::TypeAssociatedImplementationIndex
            }
            CompilationFactKey::ImportedSymbolSkeleton => Self::ImportedSymbolSkeleton,
            CompilationFactKey::PackageInterfaceExportBundle => Self::PackageInterfaceExportBundle,
            CompilationFactKey::SemanticDiagnostics => Self::SemanticDiagnostics,
            CompilationFactKey::ExecutionGuaranteeDiagnostics => {
                Self::ExecutionGuaranteeDiagnostics
            }
            CompilationFactKey::ImportedStandardLibraryRecognition => {
                Self::ImportedStandardLibraryRecognition
            }
            CompilationFactKey::SourceUnitSyntax(_) => Self::SourceUnitSyntax,
            CompilationFactKey::SourceReferenceIndex(_) => Self::SourceReferenceIndex,
            CompilationFactKey::SymbolGraph => Self::SymbolGraph,
            CompilationFactKey::Symbol(_) => Self::Symbol,
            CompilationFactKey::SyntaxTree => Self::SyntaxTree,
        }
    }
}

pub(crate) const fn records_trace(mode: CompilationProfileMode) -> bool {
    matches!(mode, CompilationProfileMode::Trace)
}

pub(crate) const fn result_outcome<T, E>(result: &Result<T, E>) -> CompilationProfileOutcome {
    if result.is_ok() {
        CompilationProfileOutcome::Completed
    } else {
        CompilationProfileOutcome::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::{ProfileMetricKind, ProfileOperation, ProfileQueryKind};

    #[test]
    fn descriptor_ids_are_schema_locked() {
        assert_eq!(
            ProfileOperation::all().map(ProfileOperation::id),
            [
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22
            ]
        );

        assert_eq!(
            ProfileMetricKind::all().map(ProfileMetricKind::id),
            [
                2_000, 2_001, 2_002, 2_003, 2_004, 2_005, 2_006, 2_007, 2_008, 2_009, 2_010, 2_011,
                2_012, 2_013, 2_016, 2_017, 2_018, 2_033, 2_019, 2_020, 2_021, 2_022, 2_023, 2_024,
                2_025, 2_026, 2_027, 2_028, 2_029, 2_030, 2_031, 2_032, 2_014, 2_015, 2_034,
            ]
        );

        assert_eq!(
            ProfileQueryKind::all().map(ProfileQueryKind::id),
            [
                1_001, 1_002, 1_003, 1_006, 1_007, 1_011, 1_012, 1_013, 1_014, 1_017, 1_019, 1_024,
                1_027, 1_028, 1_029, 1_030, 1_031, 1_032, 1_033, 1_034, 1_035, 1_036, 1_037, 1_038,
                1_039, 1_040, 1_041, 1_042, 1_043, 1_044, 1_045, 1_046, 1_047, 1_048, 1_049, 1_051,
                1_052, 1_053, 1_054, 1_055, 1_056, 1_057, 1_058, 1_059, 1_060, 1_061, 1_062, 1_063,
                1_064, 1_066, 1_067, 1_068, 1_069, 1_070, 1_071, 1_072, 1_073, 1_074, 1_075, 1_076,
                1_077, 1_078, 1_079, 1_080, 1_081, 1_082, 1_083, 1_084, 1_085, 1_086, 1_087, 1_088,
                1_089,
            ]
        );
    }
}
