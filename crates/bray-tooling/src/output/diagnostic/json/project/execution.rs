use serde::Serialize;

use super::command::DiagnosticProjectCommandFailureJson;
use crate::output::path_to_output_string;

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticProfileContextJson {
    package: String,
    product: String,
    target: String,
    cpu: String,
}

impl DiagnosticProfileContextJson {
    fn from_context(context: &bray_diagnostics::DiagnosticProfileContext) -> Self {
        Self {
            package: context.package.structured_output_source().to_owned(),
            product: context.product.structured_output_source().to_owned(),
            target: context.target.structured_output_source().to_owned(),
            cpu: context.cpu.structured_output_source().to_owned(),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticProfileComparisonProblemJson {
    Context {
        before: DiagnosticProfileContextJson,
        after: DiagnosticProfileContextJson,
    },
    Descriptor {
        kind: &'static str,
        id: u16,
    },
}

impl DiagnosticProfileComparisonProblemJson {
    pub(super) fn from_problem(problem: &bray_diagnostics::DiagnosticProfileComparisonProblem) -> Self {
        match problem {
            bray_diagnostics::DiagnosticProfileComparisonProblem::Context { before, after } => Self::Context {
                before: DiagnosticProfileContextJson::from_context(before),
                after: DiagnosticProfileContextJson::from_context(after),
            },
            bray_diagnostics::DiagnosticProfileComparisonProblem::Descriptor { kind, id } => {
                Self::Descriptor { kind: profile_descriptor_kind_key(*kind), id: *id }
            }
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticTestBatchProblemJson {
    NoPlans,
    TooManyPlans {
        count: u64,
        maximum: u64,
    },
    EmptyIdentity {
        plan: u64,
    },
    IdentityTooLong {
        plan: u64,
        length: u64,
        maximum: u64,
    },
    IdentityCharacter {
        plan: u64,
        offset: u64,
    },
    NoWorkers {
        plan: u64,
    },
    TooManyFilters {
        plan: u64,
        count: u64,
        maximum: u64,
    },
    EmptyFilter {
        plan: u64,
        filter: u64,
    },
    FilterTooLong {
        plan: u64,
        filter: u64,
        length: u64,
        maximum: u64,
    },
    DuplicateIdentity {
        plan: u64,
        first: u64,
    },
    TextTooLong {
        length: u64,
        maximum: u64,
    },
}

impl From<bray_diagnostics::DiagnosticTestBatchProblem> for DiagnosticTestBatchProblemJson {
    fn from(problem: bray_diagnostics::DiagnosticTestBatchProblem) -> Self {
        use bray_diagnostics::DiagnosticTestBatchProblem as Problem;

        match problem {
            Problem::NoPlans => Self::NoPlans,
            Problem::TooManyPlans { count, maximum } => Self::TooManyPlans { count, maximum },
            Problem::EmptyIdentity { plan } => Self::EmptyIdentity { plan },
            Problem::IdentityTooLong { plan, length, maximum } => Self::IdentityTooLong { plan, length, maximum },
            Problem::IdentityCharacter { plan, offset } => Self::IdentityCharacter { plan, offset },
            Problem::NoWorkers { plan } => Self::NoWorkers { plan },
            Problem::TooManyFilters { plan, count, maximum } => Self::TooManyFilters { plan, count, maximum },
            Problem::EmptyFilter { plan, filter } => Self::EmptyFilter { plan, filter },
            Problem::FilterTooLong { plan, filter, length, maximum } => {
                Self::FilterTooLong { plan, filter, length, maximum }
            }
            Problem::DuplicateIdentity { plan, first } => Self::DuplicateIdentity { plan, first },
            Problem::TextTooLong { length, maximum } => Self::TextTooLong { length, maximum },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticProfileValidationProblemJson {
    SchemaRevision {
        expected: u32,
        actual: u32,
    },
    DuplicateDescriptor {
        kind: &'static str,
        id: u16,
    },
    DuplicateObservation {
        kind: &'static str,
        id: u16,
    },
    UnknownDescriptor {
        kind: &'static str,
        id: u16,
    },
    UnknownDescriptorName {
        kind: &'static str,
        id: u16,
        name: String,
    },
    MismatchedDescriptorIdentity {
        kind: &'static str,
        id: u16,
        name: String,
        expected: u16,
    },
    InvalidRuntimeArtifactIdentity {
        index: usize,
    },
    NonCanonicalRuntimeArtifacts {
        first: String,
        second: String,
    },
    InvalidRuntimeRole {
        index: usize,
    },
    NonCanonicalRuntimeRoles {
        first: String,
        second: String,
    },
    InvalidNativeCallbackEntry {
        index: usize,
    },
    NonCanonicalNativeCallbackEntries {
        first: String,
        second: String,
    },
    InvalidSchedulerStatistics,
    InvalidQueryStatistics {
        id: u16,
    },
    InvalidNativeCodegenInventory,
}

impl DiagnosticProfileValidationProblemJson {
    pub(super) fn from_problem(problem: &bray_diagnostics::DiagnosticProfileValidationProblem) -> Self {
        use bray_diagnostics::DiagnosticProfileValidationProblem as Problem;

        match problem {
            Problem::SchemaRevision { expected, actual } => {
                Self::SchemaRevision { expected: *expected, actual: *actual }
            }
            Problem::DuplicateDescriptor { kind, id } => {
                Self::DuplicateDescriptor { kind: profile_descriptor_kind_key(*kind), id: *id }
            }
            Problem::DuplicateObservation { kind, id } => {
                Self::DuplicateObservation { kind: profile_descriptor_kind_key(*kind), id: *id }
            }
            Problem::UnknownDescriptor { kind, id } => {
                Self::UnknownDescriptor { kind: profile_descriptor_kind_key(*kind), id: *id }
            }
            Problem::UnknownDescriptorName { kind, id, name } => Self::UnknownDescriptorName {
                kind: profile_descriptor_kind_key(*kind),
                id: *id,
                name: name.structured_output_source().to_owned(),
            },
            Problem::MismatchedDescriptorIdentity { kind, id, name, expected } => Self::MismatchedDescriptorIdentity {
                kind: profile_descriptor_kind_key(*kind),
                id: *id,
                name: name.structured_output_source().to_owned(),
                expected: *expected,
            },
            Problem::InvalidRuntimeArtifactIdentity { index } => Self::InvalidRuntimeArtifactIdentity { index: *index },
            Problem::NonCanonicalRuntimeArtifacts { first, second } => Self::NonCanonicalRuntimeArtifacts {
                first: first.structured_output_source().to_owned(),
                second: second.structured_output_source().to_owned(),
            },
            Problem::InvalidRuntimeRole { index } => Self::InvalidRuntimeRole { index: *index },
            Problem::NonCanonicalRuntimeRoles { first, second } => Self::NonCanonicalRuntimeRoles {
                first: first.structured_output_source().to_owned(),
                second: second.structured_output_source().to_owned(),
            },
            Problem::InvalidNativeCallbackEntry { index } => Self::InvalidNativeCallbackEntry { index: *index },
            Problem::NonCanonicalNativeCallbackEntries { first, second } => Self::NonCanonicalNativeCallbackEntries {
                first: first.structured_output_source().to_owned(),
                second: second.structured_output_source().to_owned(),
            },
            Problem::InvalidSchedulerStatistics => Self::InvalidSchedulerStatistics,
            Problem::InvalidQueryStatistics { id } => Self::InvalidQueryStatistics { id: *id },
            Problem::InvalidNativeCodegenInventory => Self::InvalidNativeCodegenInventory,
        }
    }
}

const fn profile_descriptor_kind_key(kind: bray_diagnostics::DiagnosticProfileDescriptorKind) -> &'static str {
    match kind {
        bray_diagnostics::DiagnosticProfileDescriptorKind::Operation => "operation",
        bray_diagnostics::DiagnosticProfileDescriptorKind::Query => "query",
        bray_diagnostics::DiagnosticProfileDescriptorKind::Metric => "metric",
    }
}

#[derive(Serialize)]
#[serde(tag = "category", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticProjectProcessFailureJson {
    Io {
        error: &'static str,
    },
    SynchronizationPoisoned,
}

impl DiagnosticProjectProcessFailureJson {
    pub(super) fn from_failure(failure: bray_diagnostics::DiagnosticProjectProcessFailure) -> Self {
        use bray_diagnostics::DiagnosticProjectProcessFailure as Failure;

        match failure {
            Failure::Io(error) => Self::Io { error: error.as_str() },
            Failure::SynchronizationPoisoned => Self::SynchronizationPoisoned,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticTestExecutionPlanProblemJson {
    InvocationCountMismatch {
        entries: u32,
        invocations: u32,
    },
    InvocationIdentityMismatch {
        test: String,
    },
    DuplicateIdentity {
        test: String,
    },
    CaptureBudgetExceeded {
        test: String,
        required_bytes: u64,
        maximum_bytes: u64,
    },
}

pub(super) fn test_execution_plan_failure_json(
    problem: &bray_diagnostics::DiagnosticTestExecutionPlanProblem,
) -> DiagnosticProjectCommandFailureJson {
    use bray_diagnostics::DiagnosticTestExecutionPlanProblem as Problem;

    let problem = match problem {
        Problem::InvocationCountMismatch { entries, invocations } => {
            DiagnosticTestExecutionPlanProblemJson::InvocationCountMismatch {
                entries: *entries,
                invocations: *invocations,
            }
        }
        Problem::InvocationIdentityMismatch(test) => {
            DiagnosticTestExecutionPlanProblemJson::InvocationIdentityMismatch { test: test.as_str().to_owned() }
        }
        Problem::DuplicateIdentity(test) => {
            DiagnosticTestExecutionPlanProblemJson::DuplicateIdentity { test: test.as_str().to_owned() }
        }
        Problem::CaptureBudgetExceeded { test, required_bytes, maximum_bytes } => {
            DiagnosticTestExecutionPlanProblemJson::CaptureBudgetExceeded {
                test: test.as_str().to_owned(),
                required_bytes: *required_bytes,
                maximum_bytes: *maximum_bytes,
            }
        }
    };

    DiagnosticProjectCommandFailureJson::TestExecutionPlan { problem }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticProjectSelectionJson {
    WorkerCountZero,
    ProfileRequiresCompilation,
    InvalidStandardLibraryRoot {
        path: String,
    },
    InvalidPackageIdentity {
        value: String,
    },
    InvalidSourcePackageIdentity {
        value: String,
    },
    InvalidPackageVersion {
        value: String,
    },
    InvalidProductIdentity {
        value: String,
    },
    DependencyArgumentCountMismatch {
        products: u32,
        interfaces: u32,
        implementations: u32,
    },
    InvalidDependencyProduct {
        value: String,
    },
    InvalidPlatformServiceBinding {
        value: String,
    },
    NoMatchingProduct {
        selection: String,
    },
    NoMatchingSelection {
        package: Option<String>,
        product: Option<String>,
        target: Option<String>,
    },
    SingleProductRequired {
        actual: u32,
    },
    InvalidPackageSelector {
        value: String,
    },
    UnknownPackage {
        value: String,
    },
    UnknownTarget {
        value: String,
    },
    UnavailableCpu(UnavailableCpuJson),
    TestTargetAmbiguous {
        product: String,
        targets: Vec<String>,
    },
    ProductTargetUnavailable {
        product: String,
        target: String,
    },
    InvalidInstallName {
        value: String,
    },
    MissingExecutable,
    MissingExecutableOutput,
    MissingTestExecutableOutput,
    MissingTestCatalogOutput,
    MissingReusableBuildIdentity {
        product: String,
    },
    ReusableBuildIdentityMismatch {
        product: String,
        part: &'static str,
    },
    TargetRequired,
    InvalidTestFilter {
        value: String,
    },
    InvalidLocale {
        value: String,
    },
}

/// A CPU name that a target does not offer, with the names that it does.
#[derive(Debug, Serialize)]
pub(in crate::output::diagnostic::json) struct UnavailableCpuJson {
    cpu: String,
    target: String,
    available: Vec<String>,
}

impl UnavailableCpuJson {
    pub(in crate::output::diagnostic::json) fn from_cpu(cpu: &bray_diagnostics::DiagnosticUnavailableCpu) -> Self {
        Self {
            cpu: cpu.cpu.structured_output_source().to_owned(),
            target: cpu.target.as_str().to_owned(),
            available: cpu.available.iter().map(|name| name.as_str().to_owned()).collect(),
        }
    }
}

impl DiagnosticProjectSelectionJson {
    pub(in crate::output::diagnostic::json) fn from_problem(
        problem: &bray_diagnostics::DiagnosticProjectSelectionProblem,
    ) -> Self {
        use bray_diagnostics::DiagnosticProjectSelectionProblem as Problem;

        match problem {
            Problem::WorkerCountZero => Self::WorkerCountZero,
            Problem::ProfileRequiresCompilation => Self::ProfileRequiresCompilation,
            Problem::InvalidStandardLibraryRoot { path } => {
                Self::InvalidStandardLibraryRoot { path: path_to_output_string(path) }
            }
            Problem::InvalidPackageIdentity(value) => {
                Self::InvalidPackageIdentity { value: value.structured_output_source().to_owned() }
            }
            Problem::InvalidSourcePackageIdentity(value) => {
                Self::InvalidSourcePackageIdentity { value: value.structured_output_source().to_owned() }
            }
            Problem::InvalidPackageVersion(value) => {
                Self::InvalidPackageVersion { value: value.structured_output_source().to_owned() }
            }
            Problem::InvalidProductIdentity(value) => {
                Self::InvalidProductIdentity { value: value.structured_output_source().to_owned() }
            }
            Problem::DependencyArgumentCountMismatch { products, interfaces, implementations } => {
                Self::DependencyArgumentCountMismatch {
                    products: *products,
                    interfaces: *interfaces,
                    implementations: *implementations,
                }
            }
            Problem::InvalidDependencyProduct(value) => {
                Self::InvalidDependencyProduct { value: value.structured_output_source().to_owned() }
            }
            Problem::InvalidPlatformServiceBinding(value) => {
                Self::InvalidPlatformServiceBinding { value: value.structured_output_source().to_owned() }
            }
            Problem::NoMatchingProduct(selection) => Self::NoMatchingProduct {
                selection: selection.structured_output_source().to_owned(),
            },
            Problem::NoMatchingSelection { package, product, target } => Self::NoMatchingSelection {
                package: package.as_ref().map(|value| value.structured_output_source().to_owned()),
                product: product.as_ref().map(|value| value.structured_output_source().to_owned()),
                target: target.as_ref().map(|value| value.structured_output_source().to_owned()),
            },
            Problem::SingleProductRequired { actual } => Self::SingleProductRequired { actual: *actual },
            Problem::InvalidPackageSelector(value) => {
                Self::InvalidPackageSelector { value: value.structured_output_source().to_owned() }
            }
            Problem::UnknownPackage(value) => {
                Self::UnknownPackage { value: value.structured_output_source().to_owned() }
            }
            Problem::UnknownTarget(value) => Self::UnknownTarget { value: value.structured_output_source().to_owned() },
            Problem::UnavailableCpu(cpu) => Self::UnavailableCpu(UnavailableCpuJson::from_cpu(cpu)),
            Problem::TestTargetAmbiguous { product, targets } => Self::TestTargetAmbiguous {
                product: product.as_str().to_owned(),
                targets: targets.iter().map(|target| target.as_str().to_owned()).collect(),
            },
            Problem::ProductTargetUnavailable { product, target } => Self::ProductTargetUnavailable {
                product: product.as_str().to_owned(),
                target: target.as_str().to_owned(),
            },
            Problem::InvalidInstallName(value) => {
                Self::InvalidInstallName { value: value.structured_output_source().to_owned() }
            }
            Problem::MissingExecutable => Self::MissingExecutable,
            Problem::MissingExecutableOutput => Self::MissingExecutableOutput,
            Problem::MissingTestExecutableOutput => Self::MissingTestExecutableOutput,
            Problem::MissingTestCatalogOutput => Self::MissingTestCatalogOutput,
            Problem::MissingReusableBuildIdentity(product) => {
                Self::MissingReusableBuildIdentity { product: product.as_str().to_owned() }
            }
            Problem::ReusableBuildIdentityMismatch { product, part } => Self::ReusableBuildIdentityMismatch {
                product: product.as_str().to_owned(),
                part: part.as_str(),
            },
            Problem::TargetRequired => Self::TargetRequired,
            Problem::InvalidTestFilter(value) => {
                Self::InvalidTestFilter { value: value.structured_output_source().to_owned() }
            }
            Problem::InvalidLocale(value) => Self::InvalidLocale { value: value.structured_output_source().to_owned() },
        }
    }
}
