//! Versioned compiler profile reports and presentation-neutral analysis.

#![forbid(unsafe_code)]

mod analysis;
mod descriptor;
mod model;
#[cfg(test)]
mod test_support;
mod text;
mod validation;

pub use analysis::{
    CompilationProfileComparison, CompilationProfileComparisonError, CompilationProfileMetricChange,
    CompilationProfileOperationChange, CompilationProfileQueryChange, CompilationProfileQueryTotals,
    CompilationProfileSummary,
};
pub use descriptor::{ProfileMetricKind, ProfileOperation, ProfileQueryKind};
pub use model::{
    COMPILATION_PROFILE_SCHEMA_REVISION, CompilationProfileAggregation, CompilationProfileCategory,
    CompilationProfileCodegenDependency, CompilationProfileCodegenInstance, CompilationProfileCodegenUnit,
    CompilationProfileConfiguration, CompilationProfileContext, CompilationProfileCountDistribution,
    CompilationProfileDescriptorCatalog, CompilationProfileDurationDistribution, CompilationProfileEvent,
    CompilationProfileLibraryArtifact, CompilationProfileMetric, CompilationProfileMetricDescriptor,
    CompilationProfileMode, CompilationProfileNativeCodegen, CompilationProfileNativeDemand,
    CompilationProfileNativeDemandKind, CompilationProfileNativeRuntimeDemand, CompilationProfileOperationDescriptor,
    CompilationProfileOperationStatistics, CompilationProfileOutcome, CompilationProfileQueryDescriptor,
    CompilationProfileQueryStatistics, CompilationProfileReport, CompilationProfileRuntimeArtifact,
    CompilationProfileSchedulerStatistics, CompilationProfileSchedulingWaveStatistics, CompilationProfileSubject,
    CompilationProfileSubjectKind, CompilationProfileTimeBreakdown, CompilationProfileUnit,
};
pub use text::ProfileText;
pub use validation::{CompilationProfileDescriptorKind, CompilationProfileValidationError};
