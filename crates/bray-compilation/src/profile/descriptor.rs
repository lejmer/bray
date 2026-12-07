use crate::fact::CompilationFactKey;
use bray_profile::{
    CompilationProfileAggregation, CompilationProfileCategory, CompilationProfileMode, CompilationProfileOutcome,
    CompilationProfileSubjectKind, CompilationProfileUnit,
};

impl ProfileQueryKind {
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
            CompilationFactKey::ProvisionalExpressionSemantics(_) => Self::ProvisionalExpressionSemantics,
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
            CompilationFactKey::TraitImplementationConformance(_) => Self::TraitImplementationConformance,
            CompilationFactKey::GenericConstraintSatisfaction(_) => Self::GenericConstraintSatisfaction,
            CompilationFactKey::ImplementationSelection(_) => Self::ImplementationSelection,
            CompilationFactKey::IterationSource(_) => Self::IterationSource,
            CompilationFactKey::ImportedSemanticGraph(_) => Self::ImportedSemanticGraph,
            CompilationFactKey::ImportedSemanticRecord(_) => Self::ImportedSemanticRecord,
            CompilationFactKey::ImportedConstantCallableBody(_) => Self::ImportedConstantCallableBody,
            CompilationFactKey::ImportedExecutableTemplate(_) => Self::ImportedExecutableTemplate,
            CompilationFactKey::ImplementationParticipation(_) => Self::ImplementationParticipation,
            CompilationFactKey::ImplementationCoherence => Self::ImplementationCoherence,
            CompilationFactKey::CallableOverloadValidation => Self::CallableOverloadValidation,
            CompilationFactKey::ForeignCallableContract(_) => Self::ForeignCallableContract,
            CompilationFactKey::ForeignStaticContract(_) => Self::ForeignStaticContract,
            CompilationFactKey::ForeignCallableValidation => Self::ForeignCallableValidation,
            CompilationFactKey::TypeAssociatedSurface(_) => Self::TypeAssociatedSurface,
            CompilationFactKey::DeclaredTypeRepresentation(_) => Self::DeclaredTypeRepresentation,
            CompilationFactKey::TypeAssociatedImplementationIndex => Self::TypeAssociatedImplementationIndex,
            CompilationFactKey::ImportedSymbolSkeleton => Self::ImportedSymbolSkeleton,
            CompilationFactKey::PackageInterfaceExportBundle => Self::PackageInterfaceExportBundle,
            CompilationFactKey::SemanticDiagnostics => Self::SemanticDiagnostics,
            CompilationFactKey::ExecutionGuaranteeDiagnostics => Self::ExecutionGuaranteeDiagnostics,
            CompilationFactKey::ImportedStandardLibraryRecognition => Self::ImportedStandardLibraryRecognition,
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
