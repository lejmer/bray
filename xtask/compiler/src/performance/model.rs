use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub(super) const SCHEMA_REVISION: u32 = 1;
pub(super) const MAX_SAMPLE_COUNT: u32 = 10_000;
pub(super) const MAX_SECTION_COUNT: usize = 512;
pub(super) const MAX_RETAINED_INPUT_COUNT: usize = 4_096;
pub(super) const MAX_DYNAMIC_LIBRARY_COUNT: usize = 256;
pub(super) const MAX_PLATFORM_OPERATION_COUNT: usize = 32;
pub(super) const MAX_COMPILATION_INPUT_COUNT: usize = 256;
pub(super) const MAX_TOOL_ARGUMENT_COUNT: usize = 4_096;
pub(super) const MAX_TOOL_ENVIRONMENT_COUNT: usize = 256;
pub(super) const MAX_RESPONSE_FILE_COUNT: usize = 16;
pub(super) const PROCESS_EXECUTION_SCOPE: &str = "wall-clock process execution including startup and teardown";
pub(super) const COMPILER_PROCESS_SCOPE: &str = "wall-clock compiler process execution including startup and teardown";
pub(super) const COMPILER_WORK_SCOPE: &str = "compiler-reported work excluding compiler process startup and teardown";
pub(super) const BRAY_EXECUTION_SCOPE: &str =
    "language-controlled workload execution excluding harness process startup and teardown";
pub(super) const STORAGE_OBSERVATION_SCOPE: &str = "generated memory work in one dedicated observed execution";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct PerformanceReport {
    pub schema_revision: u32,
    pub identity: ReportIdentity,
    pub conformance_failures: Vec<String>,
    pub application_compilation: CompilationComparisonReport,
    pub library_compilation: CompilationComparisonReport,
    pub optimization_artifacts: Vec<OptimizationArtifactReport>,
    pub workloads: Vec<WorkloadReport>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct OptimizationArtifactReport {
    pub partition: String,
    pub path: String,
    pub bytes: u64,
    pub fallback: String,
    pub selected_by_workloads: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ReportIdentity {
    pub corpus_revision: u32,
    pub corpus_sha256: String,
    pub target: String,
    pub host: String,
    pub host_class: Option<String>,
    pub worker_budget: usize,
    pub rustc_version: String,
    pub standard_library_sha256: String,
    pub runtime_sha256: String,
    pub build_configuration: String,
    pub compiler_version: String,
    pub source_revision: String,
    pub measured_at_unix_nanoseconds: u128,
    pub llvm_version: String,
    pub runtime_linkage: RuntimeLinkage,
    pub warmup_iterations: u32,
    pub sample_iterations: u32,
    pub timer_resolution_nanoseconds: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct WorkloadReport {
    pub id: String,
    pub peer_contract: String,
    pub category: WorkloadCategory,
    pub scale: u64,
    pub units: String,
    pub expected_output_sha256: String,
    pub batching: WorkloadBatching,
    pub compilation: WorkloadCompilationReport,
    pub compiler_profile: bray_compilation::CompilationProfileReport,
    pub process_execution: ExecutionStatistics,
    pub bray_execution: ExecutionStatistics,
    pub artifacts: Vec<ArtifactReport>,
    pub observations: WorkloadObservations,
    pub peers: BTreeMap<PeerLanguage, PeerReport>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PeerLanguage {
    Rust,
    Cpp,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct PeerReport {
    pub toolchain: String,
    pub build_configuration: PeerBuildConfiguration,
    pub source_sha256: String,
    pub compilation: WorkloadCompilationReport,
    pub process_execution: ExecutionStatistics,
    pub controlled_execution: ExecutionStatistics,
    pub artifacts: Vec<ArtifactReport>,
    pub observations: WorkloadObservations,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct WorkloadCompilationReport {
    pub process_scope: String,
    pub process_elapsed_nanoseconds: u64,
    pub process_cpu_nanoseconds: u64,
    pub compiler_scope: String,
    pub compiler_elapsed_nanoseconds: u64,
    pub compiler_components_nanoseconds: BTreeMap<String, u64>,
    pub process_invocation: ToolInvocationReport,
    pub profiled_invocation: ToolInvocationReport,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct CompilationComparisonReport {
    pub kind: CompilationKind,
    pub contract: String,
    pub comparability: CompilationComparability,
    pub builds: BTreeMap<CompilationLanguage, CompilationBuildReport>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CompilationKind {
    Application,
    Library,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CompilationLanguage {
    Bray,
    Rust,
    Cpp,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum CompilationComparability {
    Comparable,
    Incomparable {
        reasons: BTreeMap<CompilationLanguage, Vec<CompilationIncomparability>>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CompilationIncomparability {
    MissingImplementation,
    MissingSourceAuthority,
    MissingPackageInputs,
    MissingModuleInputs,
    DifferentSourceUnitCount,
    DifferentSourceByteScale,
    DifferentPackageInputCount,
    DifferentModuleInputCount,
    MissingPackagedLibraryArtifact,
    MissingRuntimeArtifact,
    UnexpectedReusedArtifact,
    CompilesLibrarySourceForApplication,
    ReusesPackagedLibraryForLibraryBuild,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct CompilationBuildReport {
    pub toolchain: String,
    pub source_sha256: String,
    pub elapsed_nanoseconds: u64,
    pub cpu_nanoseconds: u64,
    pub authority: CompilationAuthority,
    pub compiler: ToolInvocationReport,
    pub linker: LinkerInvocationReport,
    pub evidence: Option<CompilationEvidenceReport>,
    pub reuse: CompilationReuseEvidence,
    pub profile: Option<bray_compilation::CompilationProfileReport>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct CompilationEvidenceReport {
    pub compiler: ToolInvocationReport,
    pub linker_map: Option<LinkerMapReport>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct CompilationReuseEvidence {
    pub packaged_library: BoundedList<RetainedInput>,
    pub runtime: BoundedList<RetainedInput>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct CompilationAuthority {
    pub source_units: u64,
    pub source_bytes: u64,
    pub packages: Vec<String>,
    pub modules: Vec<String>,
    pub library_reuse: LibraryReuse,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LibraryReuse {
    Packaged,
    Source,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub(super) enum LinkerInvocationReport {
    IntegratedCompilerDriver {
        driver: String,
        arguments: Vec<String>,
    },
    NotApplicable,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ToolInvocationReport {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub response_files: Vec<ResponseFileReport>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ResponseFileReport {
    pub path: String,
    pub contents_hex: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct PeerBuildConfiguration {
    pub target: String,
    pub compiler: String,
    pub production: PeerCompilerConfiguration,
    pub timed: PeerCompilerConfiguration,
    pub linker: String,
    pub runtime_linkage: RuntimeLinkage,
    pub post_link_actions: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RuntimeLinkage {
    StaticApplicationRuntime,
    DynamicApplicationRuntime,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WorkloadCategory {
    Small,
    CoreData,
    Formatting,
    Streaming,
    Concurrent,
    Filesystem,
    Process,
    Time,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ExecutionStatistics {
    pub scope: String,
    pub inner_iterations: u64,
    pub timer_resolution_nanoseconds: u64,
    pub raw_samples_nanoseconds: Vec<u64>,
    /// The processor time of each whole process, also where the elapsed samples cover only a part of it.
    pub cpu_samples_nanoseconds: Vec<u64>,
    pub samples_picoseconds: Vec<u64>,
    pub minimum_picoseconds: u64,
    pub median_picoseconds: u64,
    pub median_absolute_deviation_picoseconds: u64,
    pub maximum_picoseconds: u64,
    /// The mean evens out the coarse steps in which Windows counts processor time. A median would keep them.
    pub mean_cpu_picoseconds: u64,
    pub median_units_per_second: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct PeerCompilerConfiguration {
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub batching: PeerBatching,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub(super) enum PeerBatching {
    SingleExecution,
    Repeated {
        inner_iterations: u64,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub(super) enum WorkloadBatching {
    SingleExecution,
    Calibrated {
        seed_inner_iterations: u64,
        target_interval_nanoseconds: u64,
        bray_samples_nanoseconds: Vec<u64>,
        rust_samples_nanoseconds: Vec<u64>,
        cpp_samples_nanoseconds: Vec<u64>,
        selected_inner_iterations: u64,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ArtifactReport {
    pub kind: ArtifactKind,
    pub path: String,
    pub bytes: u64,
    pub sections: BoundedList<SectionSize>,
    pub dependencies: ArtifactDependencies,
    pub linker_map: Option<LinkerMapReport>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ArtifactKind {
    Executable,
    RelocatableObject,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct SectionSize {
    pub name: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ArtifactDependencies {
    pub static_archives: BoundedList<String>,
    pub static_inputs: BoundedList<RetainedInput>,
    pub dynamic_libraries: BoundedList<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct LinkerMapReport {
    pub bytes: u64,
    pub sha256: String,
    pub logical_provenance: BoundedList<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct BoundedList<T> {
    pub entries: Vec<T>,
    pub omitted_count: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) struct RetainedInput {
    pub artifact: String,
    pub member: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct WorkloadObservations {
    pub allocation_count: Observation,
    pub allocated_bytes: Observation,
    pub copied_bytes: Observation,
    pub platform_operations: BTreeMap<String, Observation>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum Observation {
    Measured {
        value: u64,
        scope: String,
    },
    Unavailable {
        reason: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ComparisonReport {
    pub schema_revision: u32,
    pub baseline_identity: ReportIdentity,
    pub candidate_identity: ReportIdentity,
    pub baseline_conformance_failures: Vec<String>,
    pub candidate_conformance_failures: Vec<String>,
    pub application_compilation: BTreeMap<CompilationLanguage, CompilationTimeComparison>,
    pub library_compilation: BTreeMap<CompilationLanguage, CompilationTimeComparison>,
    pub workloads: Vec<WorkloadComparison>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct CompilationTimeComparison {
    pub elapsed: MetricComparison,
    pub cpu: MetricComparison,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct WorkloadComparison {
    pub id: String,
    pub compilation_process: MetricComparison,
    pub compilation_cpu: MetricComparison,
    pub compiler_work: MetricComparison,
    pub process_execution: MetricComparison,
    pub process_execution_cpu: MetricComparison,
    pub bray_execution: MetricComparison,
    pub bray_execution_cpu: MetricComparison,
    pub compiler_operations: BTreeMap<String, MetricComparison>,
    pub compiler_metrics: BTreeMap<String, MetricComparison>,
    pub artifacts: Vec<ArtifactComparison>,
    pub observations: ObservationComparisonReport,
    pub peers: BTreeMap<PeerLanguage, PeerComparison>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct PeerComparison {
    pub compilation_process: MetricComparison,
    pub compilation_cpu: MetricComparison,
    pub compiler_work: MetricComparison,
    pub process_execution: MetricComparison,
    pub process_execution_cpu: MetricComparison,
    pub controlled_execution: MetricComparison,
    pub controlled_execution_cpu: MetricComparison,
    pub artifacts: Vec<ArtifactComparison>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ArtifactComparison {
    pub kind: ArtifactKind,
    pub bytes: MetricComparison,
    pub sections: BTreeMap<String, MetricComparison>,
    pub omitted_sections: MetricComparison,
    pub added_static_inputs: Vec<RetainedInput>,
    pub removed_static_inputs: Vec<RetainedInput>,
    pub omitted_static_inputs: MetricComparison,
    pub added_logical_provenance: Vec<String>,
    pub removed_logical_provenance: Vec<String>,
    pub omitted_logical_provenance: MetricComparison,
    pub added_dynamic_libraries: Vec<String>,
    pub removed_dynamic_libraries: Vec<String>,
    pub omitted_dynamic_libraries: MetricComparison,
    pub linker_map_bytes: Option<MetricComparison>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ObservationComparisonReport {
    pub allocation_count: ObservationComparison,
    pub allocated_bytes: ObservationComparison,
    pub copied_bytes: ObservationComparison,
    pub platform_operations: BTreeMap<String, ObservationComparison>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum ObservationComparison {
    Measured {
        comparison: MetricComparison,
        scope: String,
    },
    Incomparable {
        baseline: Observation,
        candidate: Observation,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct MetricComparison {
    pub baseline: u64,
    pub candidate: u64,
    pub delta: i128,
    pub delta_basis_points: Option<i128>,
    pub assessment: ChangeAssessment,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ChangeAssessment {
    Improved,
    Regressed,
    Indeterminate,
}
