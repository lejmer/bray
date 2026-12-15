//! Compiler entry points, requests, and demand-driven compiler queries.

#![forbid(unsafe_code)]

mod compilation;
mod compiler_known;
mod fact;
mod profile;
mod request;
mod target;
mod worker;

// rust-style: allow(non-thin-lib-root, reason = "shared public-API test fixtures name the compiler crate in unit and integration tests")
#[cfg(test)]
extern crate self as bray_compilation;

#[cfg(test)]
mod test_support;

pub use compilation::{
    AsyncAnalysisView, BuildConfiguration, CodegenPreparationError, Compilation, CompilationLoadError,
    CompletionCandidate, CompletionPosition, DependencyContractsView, EmissionCodegenError, EmissionCodegenErrorKind,
    ExpressionTypesView, ForeignQueryError, LinkedProductEmissionError, LiteralValuesView, LivenessView,
    NativeProductPlan, NativeProductPlanningError, PackageInterfaceExportError,
    PackageInterfaceInvalidCompilationCause, PackageInterfaceRequestMismatch, ProductEmissionError,
    ProductEmissionErrorKind, ProductEmissionInputs, ProductQueryError, ProductSourceGraph, RefinementsView,
    SemanticAvailability, SemanticQueryError, SemanticSelectionsView, StorageFlowView, TestDiscovery,
    diagnostic_native_artifact_cause,
};
pub use compiler_known::{
    CompilerKnownCatalogCheckError, CompilerKnownCatalogCheckReport, check_compiler_known_catalog,
};
pub use fact::{
    CancellationToken, FactCycle, FactQueryError, FactRuntimeError, FactRuntimeErrorKind, ImportedQueryFailure,
    ImportedSemanticRecordKey, QueryPriority, SymbolCompletionError, diagnostic_semantic_value_failure,
};
pub use profile::{
    CompilationProfileAggregation, CompilationProfileCategory, CompilationProfileConfiguration,
    CompilationProfileContext, CompilationProfileDescriptorCatalog, CompilationProfileDurationDistribution,
    CompilationProfileEvent, CompilationProfileMetric, CompilationProfileMetricDescriptor, CompilationProfileMode,
    CompilationProfileOperationDescriptor, CompilationProfileOperationStatistics, CompilationProfileOutcome,
    CompilationProfileQueryDescriptor, CompilationProfileQueryStatistics, CompilationProfileReport,
    CompilationProfileSchedulerStatistics, CompilationProfileSubject, CompilationProfileSubjectKind,
    CompilationProfileTimeBreakdown, CompilationProfileUnit,
};
pub use request::{
    CompilationOptions, CompilationRequest, DependencyInterfaceInput, PackageInterfaceExportRequest,
    PackageSourceAuthority, SemanticAnalysisLimits, source_input_digest,
};
pub use target::{SelectedTarget, SelectedTargetContext};
pub use worker::{WorkerBudget, WorkerBudgetError};
