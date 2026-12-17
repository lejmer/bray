use crate::fact::CompilationFactKey;
use bray_profile::{CompilationProfileMode, CompilationProfileOutcome, ProfileQueryKind};

pub(crate) const fn profile_query_kind(key: &CompilationFactKey) -> ProfileQueryKind {
    match key {
        CompilationFactKey::TargetValidity(_) => ProfileQueryKind::TargetValidity,
        CompilationFactKey::ModuleContributionGate(_) => ProfileQueryKind::ModuleContributionGate,
        CompilationFactKey::CallableTypeDirectives(_) => ProfileQueryKind::CallableTypeDirectives,
        CompilationFactKey::BoundUnit(_) => ProfileQueryKind::BoundUnit,
        CompilationFactKey::CheckDiagnostics => ProfileQueryKind::CheckDiagnostics,
        CompilationFactKey::DeclaredUnits => ProfileQueryKind::DeclaredUnits,
        CompilationFactKey::ConstantInstance(_) => ProfileQueryKind::ConstantInstance,
        CompilationFactKey::ConstantCall(_) => ProfileQueryKind::ConstantCall,
        CompilationFactKey::ConstantBodyTemplate(_) => ProfileQueryKind::ConstantBodyTemplate,
        CompilationFactKey::ContractClauseEntries(_) => ProfileQueryKind::ContractClauseEntries,
        CompilationFactKey::ConstantCallCycle(_) => ProfileQueryKind::ConstantCallCycle,
        CompilationFactKey::CheckedControlFlow(_) => ProfileQueryKind::CheckedControlFlow,
        CompilationFactKey::CheckedPatterns(_) => ProfileQueryKind::CheckedPatterns,
        CompilationFactKey::StoragePlan(_) => ProfileQueryKind::StoragePlan,
        CompilationFactKey::StorageCleanup(_) => ProfileQueryKind::StorageCleanup,
        CompilationFactKey::MemoryOperations(_) => ProfileQueryKind::MemoryOperations,
        CompilationFactKey::VisibleBody(_) => ProfileQueryKind::VisibleBody,
        CompilationFactKey::UnwindCandidate(_) => ProfileQueryKind::UnwindCandidate,
        CompilationFactKey::UnwindBehavior(_) => ProfileQueryKind::UnwindBehavior,
        CompilationFactKey::ExecutionCandidates(_) => ProfileQueryKind::ExecutionCandidates,
        CompilationFactKey::CertifiedExecution(_) => ProfileQueryKind::CertifiedExecution,
        CompilationFactKey::CleanupCompletion(_) => ProfileQueryKind::CleanupCompletion,
        CompilationFactKey::SelectedBodyBehavior(_) => ProfileQueryKind::SelectedBodyBehavior,
        CompilationFactKey::PreparedBodyAnalysis(_) => ProfileQueryKind::PreparedBodyAnalysis,
        CompilationFactKey::ResultDependencyComponent(_) => ProfileQueryKind::ResultDependencyComponent,
        CompilationFactKey::BodySemantics(_) => ProfileQueryKind::BodySemantics,
        CompilationFactKey::CheckedBodyBehavior(_) => ProfileQueryKind::CheckedBodyBehavior,
        CompilationFactKey::LoweredUnit(_) => ProfileQueryKind::LoweredUnit,
        CompilationFactKey::SourceOutputUnit(_) => ProfileQueryKind::SourceOutputUnit,
        CompilationFactKey::CodegenArtifact(_) => ProfileQueryKind::CodegenArtifact,
        CompilationFactKey::OptimizedMir(_) => ProfileQueryKind::OptimizedMir,
        CompilationFactKey::GeneratedLifecycle(..) => ProfileQueryKind::GeneratedLifecycle,
        CompilationFactKey::DestructionBody(..) => ProfileQueryKind::DestructionBody,
        CompilationFactKey::NativeProduct(_) => ProfileQueryKind::NativeProduct,
        CompilationFactKey::DeclaredValueTypeTemplates(_) => ProfileQueryKind::DeclaredValueTypeTemplates,
        CompilationFactKey::ExpressionSemantics(_) => ProfileQueryKind::ExpressionSemantics,
        CompilationFactKey::ProvisionalExpressionSemantics(_) => ProfileQueryKind::ProvisionalExpressionSemantics,
        CompilationFactKey::SymbolicConstantTerm(_) => ProfileQueryKind::SymbolicConstantTerm,
        CompilationFactKey::DeclarationChunk(_) => ProfileQueryKind::DeclarationChunk,
        CompilationFactKey::DeclarationTable => ProfileQueryKind::DeclarationTable,
        CompilationFactKey::ProductSourceGraph => ProfileQueryKind::ProductSourceGraph,
        CompilationFactKey::ProductSemantics => ProfileQueryKind::ProductSemantics,
        CompilationFactKey::TestDiscovery(_) => ProfileQueryKind::TestDiscovery,
        CompilationFactKey::DiscoverySymbolGraph => ProfileQueryKind::DiscoverySymbolGraph,
        CompilationFactKey::DependencyInterface(_) => ProfileQueryKind::DependencyInterface,
        CompilationFactKey::DependencyImplementation(_) => ProfileQueryKind::DependencyImplementation,
        CompilationFactKey::ImportedDiagnostics => ProfileQueryKind::ImportedDiagnostics,
        CompilationFactKey::ImplementationHeaderIndex => ProfileQueryKind::ImplementationHeaderIndex,
        CompilationFactKey::ImplementationCandidateSet(_) => ProfileQueryKind::ImplementationCandidateSet,
        CompilationFactKey::TraitImplementationConformance(_) => ProfileQueryKind::TraitImplementationConformance,
        CompilationFactKey::GenericConstraintSatisfaction(_) => ProfileQueryKind::GenericConstraintSatisfaction,
        CompilationFactKey::ImplementationSelection(_) => ProfileQueryKind::ImplementationSelection,
        CompilationFactKey::IterationSource(_) => ProfileQueryKind::IterationSource,
        CompilationFactKey::ImportedSemanticGraph(_) => ProfileQueryKind::ImportedSemanticGraph,
        CompilationFactKey::ImportedSemanticRecord(_) => ProfileQueryKind::ImportedSemanticRecord,
        CompilationFactKey::ImportedConstantCallableBody(_) => ProfileQueryKind::ImportedConstantCallableBody,
        CompilationFactKey::ImportedExecutableTemplate(_) => ProfileQueryKind::ImportedExecutableTemplate,
        CompilationFactKey::ImplementationParticipation(_) => ProfileQueryKind::ImplementationParticipation,
        CompilationFactKey::ImplementationCoherence => ProfileQueryKind::ImplementationCoherence,
        CompilationFactKey::CallableOverloadValidation => ProfileQueryKind::CallableOverloadValidation,
        CompilationFactKey::ForeignCallableContract(_) => ProfileQueryKind::ForeignCallableContract,
        CompilationFactKey::ForeignStaticContract(_) => ProfileQueryKind::ForeignStaticContract,
        CompilationFactKey::ForeignCallableValidation => ProfileQueryKind::ForeignCallableValidation,
        CompilationFactKey::TypeAssociatedSurface(_) => ProfileQueryKind::TypeAssociatedSurface,
        CompilationFactKey::DeclaredTypeRepresentation(_) => ProfileQueryKind::DeclaredTypeRepresentation,
        CompilationFactKey::DeclaredTypeRequirements(_) => ProfileQueryKind::DeclaredTypeRequirements,
        CompilationFactKey::TypeAssociatedImplementationIndex => ProfileQueryKind::TypeAssociatedImplementationIndex,
        CompilationFactKey::ImportedSymbolSkeleton => ProfileQueryKind::ImportedSymbolSkeleton,
        CompilationFactKey::PackageInterfaceExportBundle => ProfileQueryKind::PackageInterfaceExportBundle,
        CompilationFactKey::SemanticDiagnostics => ProfileQueryKind::SemanticDiagnostics,
        CompilationFactKey::ExecutionGuaranteeDiagnostics => ProfileQueryKind::ExecutionGuaranteeDiagnostics,
        CompilationFactKey::ImportedStandardLibraryRecognition => ProfileQueryKind::ImportedStandardLibraryRecognition,
        CompilationFactKey::SourceUnitSyntax(_) => ProfileQueryKind::SourceUnitSyntax,
        CompilationFactKey::SourceReferenceIndex(_) => ProfileQueryKind::SourceReferenceIndex,
        CompilationFactKey::SymbolGraph => ProfileQueryKind::SymbolGraph,
        CompilationFactKey::Symbol(_) => ProfileQueryKind::Symbol,
        CompilationFactKey::SyntaxTree => ProfileQueryKind::SyntaxTree,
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
