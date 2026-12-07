use std::sync::Arc;

use crate::{
    ExternalToolFailure, ExternalToolOutput, ExternalToolResponseFileOperation, ExternalToolStream, LinkInputId,
    LinkPlan, LinkedArtifact, StagingDestinationId, UnsupportedLinkRequirement,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticExternalToolExit, DiagnosticExternalToolFailureKind,
    DiagnosticExternalToolOperation, DiagnosticId, DiagnosticIoErrorKind, DiagnosticKind, DiagnosticLinkRequirement,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_platform::{PlatformErrorKind, PlatformOperation};

use super::diagnostics::{diagnostic_driver_identity, optimization_report_diagnostic};

pub(crate) fn failed_outcome(plan: &LinkPlan, failure: LinkFailure) -> LinkOutcome {
    LinkOutcome::failed(plan, failure, DiagnosticBag::new())
}

/// Creates stable structured diagnostics for a failure to select a driver for a link plan.
///
/// # Panics
///
/// Panics when `failure` is not a selection failure. Failures of a selected plan carry plan
/// context through [`LinkOutcome::failed`].
pub fn link_selection_failure_diagnostics(failure: &LinkFailure) -> DiagnosticBag {
    assert!(
        matches!(
            failure,
            LinkFailure::DriverIncompatible | LinkFailure::DriverUnavailable | LinkFailure::UnsupportedRequirement(_)
        ),
        "link failure {failure:?} belongs to a selected plan and needs its plan context"
    );

    DiagnosticBag::single(link_failure_diagnostic(failure))
}

fn link_failure_diagnostics_for_plan(plan: &LinkPlan, failure: &LinkFailure) -> DiagnosticBag {
    let mut diagnostic = with_plan_context(link_failure_diagnostic(failure), plan);

    match failure {
        LinkFailure::MissingInput(id) | LinkFailure::InputInaccessible { input: id, .. } => {
            let input = planned_input(plan, *id);

            diagnostic =
                diagnostic.with_arg(DiagnosticArg::link_requirement(diagnostic_input_requirement(input.kind())));

            if let crate::LinkInputSource::File(path) = input.source() {
                diagnostic = diagnostic.with_arg(DiagnosticArg::file_path(path));
            }
        }
        LinkFailure::MissingOutput(id)
        | LinkFailure::InvalidOutput(id)
        | LinkFailure::OutputInaccessible { output: id, .. } => {
            let output = planned_output(plan, *id);

            diagnostic = diagnostic
                .with_arg(DiagnosticArg::link_requirement(diagnostic_output_requirement(output.kind())))
                .with_arg(DiagnosticArg::file_path(output.destination().path()));
        }
        LinkFailure::StaleOutputRemoval { output: id, .. } => {
            diagnostic = diagnostic.with_arg(DiagnosticArg::file_path(planned_output(plan, *id).destination().path()));
        }
        LinkFailure::ResponseFile => {
            panic!("a response file failure carries its external tool diagnostic and never takes the plan path")
        }
        LinkFailure::DriverUnavailable
        | LinkFailure::DriverIncompatible
        | LinkFailure::UnsupportedRequirement(_)
        | LinkFailure::Invocation
        | LinkFailure::ToolExit(_)
        | LinkFailure::NonUnicodeArgument(_)
        | LinkFailure::ResourceExhausted
        | LinkFailure::OptimizationReport(_) => {}
    }

    DiagnosticBag::single(diagnostic)
}

/// Returns the planned input that a driver failure names.
///
/// # Panics
///
/// Panics when the plan has no such input. A driver reports only inputs of the plan it links.
fn planned_input(plan: &LinkPlan, id: LinkInputId) -> &crate::LinkInput {
    plan.input(id)
        .unwrap_or_else(|| panic!("link failure names input {id:?}, which its plan does not contain"))
}

/// Returns the planned output that a driver failure names.
///
/// # Panics
///
/// Panics when the plan has no such output. A driver reports only outputs of the plan it links.
fn planned_output(plan: &LinkPlan, id: StagingDestinationId) -> &crate::PlannedLinkedArtifact {
    plan.output(id)
        .unwrap_or_else(|| panic!("link failure names output {id:?}, which its plan does not contain"))
}

fn with_plan_context(diagnostic: Diagnostic, plan: &LinkPlan) -> Diagnostic {
    diagnostic
        .with_arg(DiagnosticArg::target_triple(bray_diagnostics::DiagnosticName::of(
            plan.target(),
        )))
        .with_arg(DiagnosticArg::actual_product_identity(bray_diagnostics::DiagnosticName::of(
            &plan.product(),
        )))
        .with_arg(DiagnosticArg::linker_driver_identity(diagnostic_driver_identity(plan.driver())))
        .with_note(
            DiagnosticNote::new(DiagnosticNoteKind::LinkPlanContext)
                .with_arg(DiagnosticArg::actual_product_identity(bray_diagnostics::DiagnosticName::of(
                    &plan.product(),
                )))
                .with_arg(DiagnosticArg::target_triple(bray_diagnostics::DiagnosticName::of(
                    plan.target(),
                )))
                .with_arg(DiagnosticArg::linker_driver_identity(diagnostic_driver_identity(plan.driver()))),
        )
}

fn link_failure_diagnostic(failure: &LinkFailure) -> Diagnostic {
    match failure {
        LinkFailure::UnsupportedRequirement(requirement) => Diagnostic::new(
            DiagnosticId::new(0),
            unsupported_requirement_diagnostic(requirement),
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::link_requirement(diagnostic_link_requirement(requirement))),
        LinkFailure::DriverUnavailable => failure_diagnostic(DiagnosticKind::LinkerDriverUnavailable),
        LinkFailure::DriverIncompatible => failure_diagnostic(DiagnosticKind::LinkerDriverIncompatible),
        LinkFailure::MissingInput(input) => failure_diagnostic(DiagnosticKind::LinkerInputMissing).with_arg(
            DiagnosticArg::input_index(
                usize::try_from(input.ordinal())
                    .unwrap_or_else(|_| unreachable!("u32 link input ordinal must fit usize")),
            )
            .unwrap_or_else(|| unreachable!("u32 link input ordinal must fit usize")),
        ),
        LinkFailure::InputInaccessible { input, kind } => failure_diagnostic(DiagnosticKind::LinkerInputReadFailed)
            .with_arg(
                DiagnosticArg::input_index(
                    usize::try_from(input.ordinal())
                        .unwrap_or_else(|_| unreachable!("u32 link input ordinal must fit usize")),
                )
                .unwrap_or_else(|| unreachable!("u32 link input ordinal must fit usize")),
            )
            .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(*kind))),
        LinkFailure::ResponseFile => failure_diagnostic(DiagnosticKind::LinkerResponseFileFailed),
        LinkFailure::Invocation => failure_diagnostic(DiagnosticKind::LinkerInvocationFailed),
        LinkFailure::ToolExit(output) => failure_diagnostic(DiagnosticKind::LinkerExternalToolExitedUnsuccessfully)
            .with_arg(DiagnosticArg::external_tool_exit(DiagnosticExternalToolExit::new(
                output.exit_code(),
                output.standard_output(),
                output.standard_error(),
            )))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::ExternalToolExitRequiresCorrection)),
        LinkFailure::MissingOutput(output) => failure_diagnostic(DiagnosticKind::LinkerOutputMissing)
            .with_arg(DiagnosticArg::artifact_ordinal(output.ordinal())),
        LinkFailure::InvalidOutput(output) => failure_diagnostic(DiagnosticKind::LinkerOutputInvalid)
            .with_arg(DiagnosticArg::artifact_ordinal(output.ordinal())),
        LinkFailure::OutputInaccessible { output, kind } => failure_diagnostic(DiagnosticKind::LinkerOutputReadFailed)
            .with_arg(DiagnosticArg::artifact_ordinal(output.ordinal()))
            .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(*kind))),
        LinkFailure::StaleOutputRemoval { kind, .. } => {
            failure_diagnostic(DiagnosticKind::LinkerStaleOutputRemovalFailed)
                .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(*kind)))
        }
        LinkFailure::NonUnicodeArgument(argument) => {
            failure_diagnostic(DiagnosticKind::LinkerArgumentNotUnicode).with_arg(DiagnosticArg::file_path(argument))
        }
        LinkFailure::ResourceExhausted => failure_diagnostic(DiagnosticKind::LinkerResourceExhausted),
        LinkFailure::OptimizationReport(problem) => optimization_report_diagnostic(problem),
    }
}

fn failure_diagnostic(kind: DiagnosticKind) -> Diagnostic {
    Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
}

fn external_tool_io_diagnostics(
    plan: &LinkPlan,
    operation: DiagnosticExternalToolOperation,
    kind: std::io::ErrorKind,
) -> DiagnosticBag {
    DiagnosticBag::single(with_plan_context(
        failure_diagnostic(DiagnosticKind::LinkerExternalToolIoFailed)
            .with_arg(DiagnosticArg::external_tool_operation(operation))
            .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind))),
        plan,
    ))
}

fn external_tool_contract_diagnostics(
    plan: &LinkPlan,
    operation: DiagnosticExternalToolOperation,
    kind: DiagnosticExternalToolFailureKind,
) -> DiagnosticBag {
    DiagnosticBag::single(with_plan_context(
        failure_diagnostic(DiagnosticKind::LinkerExternalToolContractFailed)
            .with_arg(DiagnosticArg::external_tool_operation(operation))
            .with_arg(DiagnosticArg::external_tool_failure_kind(kind)),
        plan,
    ))
}

const fn response_file_operation(operation: ExternalToolResponseFileOperation) -> DiagnosticExternalToolOperation {
    match operation {
        ExternalToolResponseFileOperation::Write => DiagnosticExternalToolOperation::ResponseFileWrite,
        ExternalToolResponseFileOperation::Remove => DiagnosticExternalToolOperation::ResponseFileRemove,
    }
}

const fn stream_operation(
    stream: ExternalToolStream,
    stdout: DiagnosticExternalToolOperation,
    stderr: DiagnosticExternalToolOperation,
) -> DiagnosticExternalToolOperation {
    match stream {
        ExternalToolStream::StandardOutput => stdout,
        ExternalToolStream::StandardError => stderr,
    }
}

const fn platform_operation(operation: PlatformOperation) -> DiagnosticExternalToolOperation {
    match operation {
        PlatformOperation::ThreadSpawn => DiagnosticExternalToolOperation::ThreadSpawn,
        PlatformOperation::ThreadJoin => DiagnosticExternalToolOperation::ThreadJoin,
        PlatformOperation::ThreadRuntimeInitialization => DiagnosticExternalToolOperation::ThreadRuntimeInitialization,
        PlatformOperation::Event => DiagnosticExternalToolOperation::Event,
        PlatformOperation::EventPoll => DiagnosticExternalToolOperation::EventPoll,
        PlatformOperation::EventRegistration => DiagnosticExternalToolOperation::EventRegistration,
        PlatformOperation::VirtualMemory => DiagnosticExternalToolOperation::VirtualMemory,
        PlatformOperation::ProcessSpawn => DiagnosticExternalToolOperation::ProcessSpawn,
        PlatformOperation::ProcessSignal => DiagnosticExternalToolOperation::ProcessSignal,
        PlatformOperation::ProcessWait => DiagnosticExternalToolOperation::ProcessWait,
        PlatformOperation::SocketAddressResolution => DiagnosticExternalToolOperation::SocketAddressResolution,
        PlatformOperation::SocketAddress => DiagnosticExternalToolOperation::SocketAddress,
        PlatformOperation::SocketBind => DiagnosticExternalToolOperation::SocketBind,
        PlatformOperation::SocketConfiguration => DiagnosticExternalToolOperation::SocketConfiguration,
        PlatformOperation::SocketConnect => DiagnosticExternalToolOperation::SocketConnect,
        PlatformOperation::SocketAccept => DiagnosticExternalToolOperation::SocketAccept,
        PlatformOperation::SocketReceive => DiagnosticExternalToolOperation::SocketReceive,
        PlatformOperation::SocketSend => DiagnosticExternalToolOperation::SocketSend,
    }
}

const fn platform_failure(kind: PlatformErrorKind) -> DiagnosticExternalToolFailureKind {
    match kind {
        PlatformErrorKind::Io(_) => DiagnosticExternalToolFailureKind::Io,
        PlatformErrorKind::InvalidSize => DiagnosticExternalToolFailureKind::InvalidSize,
        PlatformErrorKind::ThreadIdentityExhausted => DiagnosticExternalToolFailureKind::ThreadIdentityExhausted,
        PlatformErrorKind::EventGenerationExhausted => DiagnosticExternalToolFailureKind::EventGenerationExhausted,
        PlatformErrorKind::InvalidEventIdentity => DiagnosticExternalToolFailureKind::InvalidEventIdentity,
        PlatformErrorKind::RuntimeThreadAlreadyInitialized => {
            DiagnosticExternalToolFailureKind::RuntimeThreadAlreadyInitialized
        }
        PlatformErrorKind::SynchronizationPoisoned => DiagnosticExternalToolFailureKind::SynchronizationPoisoned,
        PlatformErrorKind::Unsupported => DiagnosticExternalToolFailureKind::Unsupported,
    }
}

fn diagnostic_link_requirement(requirement: &UnsupportedLinkRequirement) -> DiagnosticLinkRequirement {
    match requirement {
        UnsupportedLinkRequirement::Target(target) => {
            DiagnosticLinkRequirement::Target(bray_diagnostics::DiagnosticName::of(target))
        }
        UnsupportedLinkRequirement::Product(value) => diagnostic_product_requirement(*value),
        UnsupportedLinkRequirement::Input(value) => diagnostic_input_requirement(*value),
        UnsupportedLinkRequirement::InputMode(value) => diagnostic_input_mode_requirement(*value),
        UnsupportedLinkRequirement::Output(value) => diagnostic_output_requirement(*value),
        UnsupportedLinkRequirement::SearchPath(value) => diagnostic_search_path_requirement(*value),
        UnsupportedLinkRequirement::LinkModel(value) => diagnostic_link_model_requirement(*value),
        UnsupportedLinkRequirement::DeadStrip(value) => diagnostic_dead_strip_requirement(*value),
        UnsupportedLinkRequirement::SectionGarbageCollection(value) => {
            diagnostic_section_garbage_collection_requirement(*value)
        }
        UnsupportedLinkRequirement::Debug(value) => diagnostic_debug_requirement(*value),
        UnsupportedLinkRequirement::Subsystem(value) => diagnostic_subsystem_requirement(*value),
        UnsupportedLinkRequirement::Symbol(value) => diagnostic_symbol_requirement(*value),
        UnsupportedLinkRequirement::Startup(value) => diagnostic_startup_requirement(*value),
        UnsupportedLinkRequirement::Runtime(value) => diagnostic_runtime_requirement(*value),
        UnsupportedLinkRequirement::Optimization(crate::LinkTimeOptimizationKind::ThinLto) => {
            DiagnosticLinkRequirement::OptimizationThinLto
        }
    }
}

const fn diagnostic_product_requirement(value: crate::LinkedProductKind) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkedProductKind::Executable => DiagnosticLinkRequirement::ProductExecutable,
        crate::LinkedProductKind::SharedLibrary => DiagnosticLinkRequirement::ProductSharedLibrary,
        crate::LinkedProductKind::StaticLibrary => DiagnosticLinkRequirement::ProductStaticLibrary,
    }
}

const fn diagnostic_input_requirement(value: crate::LinkInputKind) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkInputKind::RelocatableObject => DiagnosticLinkRequirement::InputRelocatableObject,
        crate::LinkInputKind::Bitcode => DiagnosticLinkRequirement::InputBitcode,
        crate::LinkInputKind::Archive => DiagnosticLinkRequirement::InputArchive,
        crate::LinkInputKind::StartupObject => DiagnosticLinkRequirement::InputStartupObject,
        crate::LinkInputKind::TerminationObject => DiagnosticLinkRequirement::InputTerminationObject,
        crate::LinkInputKind::NativeLibrary => DiagnosticLinkRequirement::InputNativeLibrary,
        crate::LinkInputKind::Framework => DiagnosticLinkRequirement::InputFramework,
    }
}

const fn diagnostic_input_mode_requirement(value: crate::LinkInputMode) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkInputMode::Ordinary => DiagnosticLinkRequirement::InputModeOrdinary,
        crate::LinkInputMode::WholeArchive => DiagnosticLinkRequirement::InputModeWholeArchive,
    }
}

const fn diagnostic_output_requirement(value: crate::LinkedArtifactKind) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkedArtifactKind::Executable => DiagnosticLinkRequirement::OutputExecutable,
        crate::LinkedArtifactKind::SharedLibrary => DiagnosticLinkRequirement::OutputSharedLibrary,
        crate::LinkedArtifactKind::StaticLibrary => DiagnosticLinkRequirement::OutputStaticLibrary,
        crate::LinkedArtifactKind::ImportLibrary => DiagnosticLinkRequirement::OutputImportLibrary,
        crate::LinkedArtifactKind::DebugCompanion => DiagnosticLinkRequirement::OutputDebugCompanion,
        crate::LinkedArtifactKind::PlatformCompanion => DiagnosticLinkRequirement::OutputPlatformCompanion,
    }
}

const fn diagnostic_search_path_requirement(value: crate::LinkSearchPathKind) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkSearchPathKind::Library => DiagnosticLinkRequirement::SearchPathLibrary,
        crate::LinkSearchPathKind::Framework => DiagnosticLinkRequirement::SearchPathFramework,
    }
}

const fn diagnostic_link_model_requirement(value: crate::LinkModel) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkModel::Default => DiagnosticLinkRequirement::LinkModelDefault,
        crate::LinkModel::Static => DiagnosticLinkRequirement::LinkModelStatic,
        crate::LinkModel::Dynamic => DiagnosticLinkRequirement::LinkModelDynamic,
    }
}

const fn diagnostic_dead_strip_requirement(value: crate::DeadStripPolicy) -> DiagnosticLinkRequirement {
    match value {
        crate::DeadStripPolicy::Preserve => DiagnosticLinkRequirement::DeadStripPreserve,
        crate::DeadStripPolicy::RemoveUnreachable => DiagnosticLinkRequirement::DeadStripRemoveUnreachable,
    }
}

const fn diagnostic_section_garbage_collection_requirement(
    value: crate::SectionGarbageCollectionPolicy,
) -> DiagnosticLinkRequirement {
    match value {
        crate::SectionGarbageCollectionPolicy::Preserve => DiagnosticLinkRequirement::SectionGarbageCollectionPreserve,
        crate::SectionGarbageCollectionPolicy::RemoveUnreferenced => {
            DiagnosticLinkRequirement::SectionGarbageCollectionRemoveUnreferenced
        }
    }
}

const fn diagnostic_debug_requirement(value: crate::DebugLinkPolicy) -> DiagnosticLinkRequirement {
    match value {
        crate::DebugLinkPolicy::None => DiagnosticLinkRequirement::DebugNone,
        crate::DebugLinkPolicy::Embedded => DiagnosticLinkRequirement::DebugEmbedded,
        crate::DebugLinkPolicy::Companion => DiagnosticLinkRequirement::DebugCompanion,
    }
}

const fn diagnostic_subsystem_requirement(value: crate::LinkSubsystem) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkSubsystem::Console => DiagnosticLinkRequirement::SubsystemConsole,
        crate::LinkSubsystem::Windowed => DiagnosticLinkRequirement::SubsystemWindowed,
        crate::LinkSubsystem::Native => DiagnosticLinkRequirement::SubsystemNative,
        crate::LinkSubsystem::WasiCommand => DiagnosticLinkRequirement::SubsystemWasiCommand,
        crate::LinkSubsystem::WasiReactor => DiagnosticLinkRequirement::SubsystemWasiReactor,
    }
}

const fn diagnostic_symbol_requirement(value: crate::LinkSymbolRequirement) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkSymbolRequirement::EntryPoint => DiagnosticLinkRequirement::SymbolEntryPoint,
        crate::LinkSymbolRequirement::ExportedSymbols => DiagnosticLinkRequirement::SymbolExportedSymbols,
        crate::LinkSymbolRequirement::RetainedSymbols => DiagnosticLinkRequirement::SymbolRetainedSymbols,
    }
}

const fn diagnostic_startup_requirement(value: crate::LinkStartupMode) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkStartupMode::NotApplicable => DiagnosticLinkRequirement::StartupNotApplicable,
        crate::LinkStartupMode::ExplicitInputs => DiagnosticLinkRequirement::StartupExplicitInputs,
        crate::LinkStartupMode::PlatformCompilerDriver => DiagnosticLinkRequirement::StartupPlatformCompilerDriver,
    }
}

const fn diagnostic_runtime_requirement(value: crate::LinkRuntimeMode) -> DiagnosticLinkRequirement {
    match value {
        crate::LinkRuntimeMode::ExplicitInput => DiagnosticLinkRequirement::RuntimeExplicitInput,
    }
}

const fn unsupported_requirement_diagnostic(requirement: &UnsupportedLinkRequirement) -> DiagnosticKind {
    match requirement {
        UnsupportedLinkRequirement::Target(_) => DiagnosticKind::LinkerUnsupportedTarget,
        UnsupportedLinkRequirement::Product(_) => DiagnosticKind::LinkerUnsupportedProduct,
        UnsupportedLinkRequirement::Input(_) => DiagnosticKind::LinkerUnsupportedInput,
        UnsupportedLinkRequirement::InputMode(_) => DiagnosticKind::LinkerUnsupportedInputMode,
        UnsupportedLinkRequirement::Output(_) => DiagnosticKind::LinkerUnsupportedOutput,
        UnsupportedLinkRequirement::SearchPath(_) => DiagnosticKind::LinkerUnsupportedSearchPath,
        UnsupportedLinkRequirement::LinkModel(_) => DiagnosticKind::LinkerUnsupportedLinkModel,
        UnsupportedLinkRequirement::DeadStrip(_) => DiagnosticKind::LinkerUnsupportedDeadStrip,
        UnsupportedLinkRequirement::SectionGarbageCollection(_) => {
            DiagnosticKind::LinkerUnsupportedSectionGarbageCollection
        }
        UnsupportedLinkRequirement::Debug(_) => DiagnosticKind::LinkerUnsupportedDebug,
        UnsupportedLinkRequirement::Subsystem(_) => DiagnosticKind::LinkerUnsupportedSubsystem,
        UnsupportedLinkRequirement::Symbol(_) => DiagnosticKind::LinkerUnsupportedSymbol,
        UnsupportedLinkRequirement::Startup(_) => DiagnosticKind::LinkerUnsupportedStartup,
        UnsupportedLinkRequirement::Runtime(_) => DiagnosticKind::LinkerUnsupportedRuntime,
        UnsupportedLinkRequirement::Optimization(_) => DiagnosticKind::LinkerUnsupportedOptimization,
    }
}

/// Structured reason one native link operation could not produce complete staged outputs.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum LinkFailure {
    /// No configured linker driver is available for the request.
    DriverUnavailable,
    /// The selected driver is incompatible with the target or product contract.
    DriverIncompatible,
    /// The selected driver does not support one typed plan requirement.
    UnsupportedRequirement(UnsupportedLinkRequirement),
    /// One planned input was unavailable at invocation time.
    MissingInput(LinkInputId),
    /// The host failed to inspect one planned input.
    InputInaccessible {
        input: LinkInputId,
        kind: std::io::ErrorKind,
    },
    /// Driver-owned response-file construction failed.
    ResponseFile,
    /// Linker or archiver invocation could not complete successfully.
    Invocation,
    /// An external linker or archiver completed with an unsuccessful status and captured output.
    ToolExit(ExternalToolOutput),
    /// One required linked output was not produced.
    MissingOutput(StagingDestinationId),
    /// One produced linked output violated its staging contract.
    InvalidOutput(StagingDestinationId),
    /// The host failed to inspect one produced linked output.
    OutputInaccessible {
        output: StagingDestinationId,
        kind: std::io::ErrorKind,
    },
    /// The host failed to remove a stale output before the archiver wrote it again.
    StaleOutputRemoval {
        output: StagingDestinationId,
        kind: std::io::ErrorKind,
    },
    /// The selected compiler driver needs Unicode arguments, and this argument, usually a path, is not valid Unicode.
    NonUnicodeArgument(std::path::PathBuf),
    /// Linking exceeded an available resource or process budget.
    ResourceExhausted,
    /// The pinned linker optimization report violated its typed contract.
    OptimizationReport(crate::LinkOptimizationReportProblem),
}

/// Atomic completion state of one native link operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkStatus {
    /// Every required staged artifact was produced and validated.
    Complete(Arc<[LinkedArtifact]>),
    /// Linking failed without returning partial staged outputs.
    Failed(LinkFailure),
    /// Cancellation was observed before a successful result was available.
    Cancelled,
}

/// Immutable native-link result and locale-neutral diagnostics.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkOutcome {
    status: LinkStatus,
    diagnostics: DiagnosticBag,
    optimization: Option<crate::LinkOptimizationReport>,
}

impl LinkOutcome {
    pub(crate) fn from_external_tool_failure(plan: &LinkPlan, failure: ExternalToolFailure) -> Self {
        match failure {
            ExternalToolFailure::Cancelled => Self::cancelled(DiagnosticBag::new()),
            ExternalToolFailure::ResponseFile { path, operation, kind } => {
                let diagnostic = with_plan_context(
                    failure_diagnostic(DiagnosticKind::LinkerResponseFileFailed)
                        .with_arg(DiagnosticArg::file_path(path))
                        .with_arg(DiagnosticArg::external_tool_operation(response_file_operation(operation)))
                        .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind))),
                    plan,
                );

                Self::failed_with_diagnostics(LinkFailure::ResponseFile, DiagnosticBag::single(diagnostic))
            }
            ExternalToolFailure::Process(error) => {
                let operation = platform_operation(error.operation());

                let diagnostics = match error.kind() {
                    PlatformErrorKind::Io(kind) => external_tool_io_diagnostics(plan, operation, kind),
                    kind => external_tool_contract_diagnostics(plan, operation, platform_failure(kind)),
                };

                Self::failed_with_diagnostics(LinkFailure::Invocation, diagnostics)
            }
            ExternalToolFailure::OutputCapture { stream, kind } => Self::failed_with_diagnostics(
                LinkFailure::Invocation,
                external_tool_io_diagnostics(
                    plan,
                    stream_operation(
                        stream,
                        DiagnosticExternalToolOperation::StandardOutputCapture,
                        DiagnosticExternalToolOperation::StandardErrorCapture,
                    ),
                    kind,
                ),
            ),
            ExternalToolFailure::InputDelivery { kind } => Self::failed_with_diagnostics(
                LinkFailure::Invocation,
                external_tool_io_diagnostics(plan, DiagnosticExternalToolOperation::StandardInputDelivery, kind),
            ),
        }
    }

    /// Creates a complete outcome from linker-produced staging records.
    pub fn complete(artifacts: impl IntoIterator<Item = LinkedArtifact>, diagnostics: DiagnosticBag) -> Self {
        let mut artifacts: Vec<_> = artifacts.into_iter().collect();

        artifacts.sort_unstable_by_key(LinkedArtifact::destination);

        Self {
            status: LinkStatus::Complete(artifacts.into()),
            diagnostics,
            optimization: None,
        }
    }

    /// Creates a failed result with a canonical plan-aware terminal diagnostic.
    pub fn failed(plan: &LinkPlan, failure: LinkFailure, diagnostics: DiagnosticBag) -> Self {
        let diagnostics = diagnostics.merged(&link_failure_diagnostics_for_plan(plan, &failure));

        Self::failed_with_diagnostics(failure, diagnostics)
    }

    fn failed_with_diagnostics(failure: LinkFailure, diagnostics: DiagnosticBag) -> Self {
        Self {
            status: LinkStatus::Failed(failure),
            diagnostics,
            optimization: None,
        }
    }

    /// Creates a cancelled result without partial staged outputs.
    pub const fn cancelled(diagnostics: DiagnosticBag) -> Self {
        Self {
            status: LinkStatus::Cancelled,
            diagnostics,
            optimization: None,
        }
    }

    /// Returns the atomic completion state.
    pub const fn status(&self) -> &LinkStatus {
        &self.status
    }

    /// Returns diagnostics produced by the completed or failed operation.
    pub const fn diagnostics(&self) -> &DiagnosticBag {
        &self.diagnostics
    }

    pub(crate) fn with_optimization_report(mut self, report: crate::LinkOptimizationReport) -> Self {
        if matches!(self.status, LinkStatus::Complete(_)) {
            self.optimization = Some(report);
        }

        self
    }

    /// Returns exact native optimization outcomes for a successful ThinLTO link.
    pub const fn optimization(&self) -> Option<&crate::LinkOptimizationReport> {
        self.optimization.as_ref()
    }

    /// Consumes the outcome and returns its diagnostics.
    pub fn into_diagnostics(self) -> DiagnosticBag {
        self.diagnostics
    }

    /// Returns complete staged artifacts only after successful validation.
    pub fn artifacts(&self) -> Option<&[LinkedArtifact]> {
        match &self.status {
            LinkStatus::Complete(artifacts) => Some(artifacts),
            LinkStatus::Failed(_) | LinkStatus::Cancelled => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use bray_diagnostics::{
        Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticIoErrorKind, DiagnosticKind, SeverityKind,
    };

    use super::{LinkFailure, LinkOutcome, LinkStatus, failed_outcome, link_selection_failure_diagnostics};
    use crate::test_support::link_plan;
    use crate::{
        DeadStripPolicy, DebugLinkPolicy, LinkInputKind, LinkInputMode, LinkModel, LinkRuntimeMode, LinkSearchPathKind,
        LinkStartupMode, LinkSubsystem, LinkSymbolRequirement, LinkTimeOptimizationKind, LinkedArtifact,
        LinkedArtifactKind, LinkedProductKind, SectionGarbageCollectionPolicy, StagingDestinationId,
        UnsupportedLinkRequirement,
    };
    use bray_platform::{PlatformError, PlatformErrorKind, PlatformOperation};
    use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostics};

    #[test]
    fn complete_outcomes_retain_linker_produced_artifacts() {
        let first = LinkedArtifact::new(LinkedArtifactKind::Executable, StagingDestinationId::new(0), NonZeroU64::MIN);

        let second = LinkedArtifact::new(
            LinkedArtifactKind::DebugCompanion,
            StagingDestinationId::new(1),
            NonZeroU64::MIN,
        );

        let outcome = LinkOutcome::complete([second, first], DiagnosticBag::new());

        let Some(artifacts) = outcome.artifacts() else {
            panic!("complete outcome must retain staged artifacts");
        };

        assert_eq!(artifacts.len(), 2);
        assert_eq!(artifacts[0].destination(), StagingDestinationId::new(0));
        assert_eq!(artifacts[1].destination(), StagingDestinationId::new(1));
    }

    #[test]
    fn failed_and_cancelled_outcomes_expose_no_partial_artifacts() {
        let failure = LinkFailure::Invocation;
        let plan = link_plan();
        let failed = LinkOutcome::failed(&plan, failure.clone(), DiagnosticBag::new());

        let diagnostics = DiagnosticBag::single(Diagnostic::new(
            DiagnosticId::new(1),
            DiagnosticKind::RequestMissingSourceInput,
            SeverityKind::Error,
        ));

        let cancelled = LinkOutcome::cancelled(diagnostics.clone());

        assert!(matches!(failed.status(), LinkStatus::Failed(_)));
        assert_eq!(failed.artifacts(), None);

        assert!(matches!(cancelled.status(), LinkStatus::Cancelled));
        assert_eq!(cancelled.artifacts(), None);
        assert_eq!(cancelled.diagnostics(), &diagnostics);
    }

    #[test]
    fn failed_outcomes_add_the_matching_plan_aware_terminal_diagnostic() {
        let plan = link_plan();
        let failed = LinkOutcome::failed(&plan, LinkFailure::Invocation, DiagnosticBag::new());

        assert!(failed.diagnostics().has_errors());

        assert!(
            failed
                .diagnostics()
                .iter()
                .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::LinkerInvocationFailed })
        );
    }

    #[test]
    fn unsupported_requirements_produce_stable_error_diagnostics() {
        let plan = link_plan();
        let target = plan.target();

        let cases = [
            (
                UnsupportedLinkRequirement::Target(target.linker_identity()),
                DiagnosticKind::LinkerUnsupportedTarget,
            ),
            (
                UnsupportedLinkRequirement::Product(LinkedProductKind::Executable),
                DiagnosticKind::LinkerUnsupportedProduct,
            ),
            (
                UnsupportedLinkRequirement::Input(LinkInputKind::Bitcode),
                DiagnosticKind::LinkerUnsupportedInput,
            ),
            (
                UnsupportedLinkRequirement::InputMode(LinkInputMode::WholeArchive),
                DiagnosticKind::LinkerUnsupportedInputMode,
            ),
            (
                UnsupportedLinkRequirement::Output(LinkedArtifactKind::Executable),
                DiagnosticKind::LinkerUnsupportedOutput,
            ),
            (
                UnsupportedLinkRequirement::SearchPath(LinkSearchPathKind::Framework),
                DiagnosticKind::LinkerUnsupportedSearchPath,
            ),
            (
                UnsupportedLinkRequirement::LinkModel(LinkModel::Static),
                DiagnosticKind::LinkerUnsupportedLinkModel,
            ),
            (
                UnsupportedLinkRequirement::DeadStrip(DeadStripPolicy::RemoveUnreachable),
                DiagnosticKind::LinkerUnsupportedDeadStrip,
            ),
            (
                UnsupportedLinkRequirement::SectionGarbageCollection(
                    SectionGarbageCollectionPolicy::RemoveUnreferenced,
                ),
                DiagnosticKind::LinkerUnsupportedSectionGarbageCollection,
            ),
            (
                UnsupportedLinkRequirement::Debug(DebugLinkPolicy::Companion),
                DiagnosticKind::LinkerUnsupportedDebug,
            ),
            (
                UnsupportedLinkRequirement::Subsystem(LinkSubsystem::Windowed),
                DiagnosticKind::LinkerUnsupportedSubsystem,
            ),
            (
                UnsupportedLinkRequirement::Symbol(LinkSymbolRequirement::EntryPoint),
                DiagnosticKind::LinkerUnsupportedSymbol,
            ),
            (
                UnsupportedLinkRequirement::Startup(LinkStartupMode::ExplicitInputs),
                DiagnosticKind::LinkerUnsupportedStartup,
            ),
            (
                UnsupportedLinkRequirement::Runtime(LinkRuntimeMode::ExplicitInput),
                DiagnosticKind::LinkerUnsupportedRuntime,
            ),
            (
                UnsupportedLinkRequirement::Optimization(LinkTimeOptimizationKind::ThinLto),
                DiagnosticKind::LinkerUnsupportedOptimization,
            ),
        ];

        for (requirement, expected) in cases {
            let diagnostics = link_selection_failure_diagnostics(&LinkFailure::UnsupportedRequirement(requirement));

            assert_eq!(diagnostics.by_kind(expected).count(), 1);
            assert_goal_state_diagnostics(&diagnostics);

            match expected {
                DiagnosticKind::LinkerUnsupportedTarget => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedTarget)
                }
                DiagnosticKind::LinkerUnsupportedProduct => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedProduct)
                }
                DiagnosticKind::LinkerUnsupportedInput => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedInput)
                }
                DiagnosticKind::LinkerUnsupportedInputMode => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedInputMode)
                }
                DiagnosticKind::LinkerUnsupportedOutput => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedOutput)
                }
                DiagnosticKind::LinkerUnsupportedSearchPath => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedSearchPath)
                }
                DiagnosticKind::LinkerUnsupportedLinkModel => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedLinkModel)
                }
                DiagnosticKind::LinkerUnsupportedDeadStrip => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedDeadStrip)
                }
                DiagnosticKind::LinkerUnsupportedSectionGarbageCollection => {
                    assert_goal_state_diagnostic_kind(
                        &diagnostics,
                        DiagnosticKind::LinkerUnsupportedSectionGarbageCollection,
                    );
                }
                DiagnosticKind::LinkerUnsupportedDebug => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedDebug)
                }
                DiagnosticKind::LinkerUnsupportedSubsystem => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedSubsystem)
                }
                DiagnosticKind::LinkerUnsupportedSymbol => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedSymbol)
                }
                DiagnosticKind::LinkerUnsupportedStartup => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedStartup)
                }
                DiagnosticKind::LinkerUnsupportedRuntime => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedRuntime)
                }
                DiagnosticKind::LinkerUnsupportedOptimization => {
                    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::LinkerUnsupportedOptimization);
                }
                _ => panic!("test case must remain an unsupported-link requirement"),
            }
        }
    }

    #[test]
    fn every_terminal_link_failure_publishes_its_exact_diagnostic() {
        let plan = link_plan();

        let cases = [
            (LinkFailure::DriverUnavailable, DiagnosticKind::LinkerDriverUnavailable),
            (LinkFailure::DriverIncompatible, DiagnosticKind::LinkerDriverIncompatible),
            (
                LinkFailure::MissingInput(crate::LinkInputId::new(0)),
                DiagnosticKind::LinkerInputMissing,
            ),
            (LinkFailure::Invocation, DiagnosticKind::LinkerInvocationFailed),
            (
                LinkFailure::MissingOutput(StagingDestinationId::new(0)),
                DiagnosticKind::LinkerOutputMissing,
            ),
            (
                LinkFailure::InvalidOutput(StagingDestinationId::new(0)),
                DiagnosticKind::LinkerOutputInvalid,
            ),
            (LinkFailure::ResourceExhausted, DiagnosticKind::LinkerResourceExhausted),
            (
                LinkFailure::NonUnicodeArgument(std::path::PathBuf::from("app.o")),
                DiagnosticKind::LinkerArgumentNotUnicode,
            ),
            (
                LinkFailure::OptimizationReport(crate::LinkOptimizationReportProblem::Inaccessible(
                    std::io::ErrorKind::PermissionDenied,
                )),
                DiagnosticKind::LinkerOptimizationReportInvalid,
            ),
        ];

        for (failure, expected) in cases {
            let outcome = failed_outcome(&plan, failure);

            match expected {
                DiagnosticKind::LinkerDriverUnavailable => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerDriverUnavailable)
                }
                DiagnosticKind::LinkerDriverIncompatible => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerDriverIncompatible)
                }
                DiagnosticKind::LinkerInputMissing => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerInputMissing)
                }
                DiagnosticKind::LinkerInvocationFailed => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerInvocationFailed)
                }
                DiagnosticKind::LinkerOutputMissing => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerOutputMissing)
                }
                DiagnosticKind::LinkerOutputInvalid => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerOutputInvalid)
                }
                DiagnosticKind::LinkerResourceExhausted => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerResourceExhausted)
                }
                DiagnosticKind::LinkerArgumentNotUnicode => {
                    assert_goal_state_diagnostic_kind(outcome.diagnostics(), DiagnosticKind::LinkerArgumentNotUnicode)
                }
                DiagnosticKind::LinkerOptimizationReportInvalid => assert_goal_state_diagnostic_kind(
                    outcome.diagnostics(),
                    DiagnosticKind::LinkerOptimizationReportInvalid,
                ),
                _ => panic!("test case must remain a terminal link failure"),
            }
        }
    }

    #[test]
    fn host_inspection_failures_preserve_their_io_category() {
        let plan = link_plan();
        let denied = DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::PermissionDenied);

        let cases = [
            (
                LinkFailure::InputInaccessible {
                    input: crate::LinkInputId::new(0),
                    kind: std::io::ErrorKind::PermissionDenied,
                },
                DiagnosticKind::LinkerInputReadFailed,
            ),
            (
                LinkFailure::OutputInaccessible {
                    output: StagingDestinationId::new(0),
                    kind: std::io::ErrorKind::PermissionDenied,
                },
                DiagnosticKind::LinkerOutputReadFailed,
            ),
            (
                LinkFailure::StaleOutputRemoval {
                    output: StagingDestinationId::new(0),
                    kind: std::io::ErrorKind::PermissionDenied,
                },
                DiagnosticKind::LinkerStaleOutputRemovalFailed,
            ),
        ];

        for (failure, expected) in cases {
            let outcome = failed_outcome(&plan, failure);

            assert_goal_state_diagnostic_kind(outcome.diagnostics(), expected);

            let diagnostic = outcome
                .diagnostics()
                .iter()
                .next()
                .expect("failed outcome must publish a diagnostic");

            assert!(diagnostic.args().contains(&denied), "{diagnostic:?}");
        }
    }

    #[test]
    fn external_tool_failures_preserve_typed_operation_and_failure_context() {
        let plan = link_plan();

        let response = LinkOutcome::from_external_tool_failure(
            &plan,
            crate::ExternalToolFailure::ResponseFile {
                path: "build/link.rsp".into(),
                operation: crate::ExternalToolResponseFileOperation::Write,
                kind: std::io::ErrorKind::PermissionDenied,
            },
        );

        assert_goal_state_diagnostic_kind(response.diagnostics(), DiagnosticKind::LinkerResponseFileFailed);

        let process = LinkOutcome::from_external_tool_failure(
            &plan,
            crate::ExternalToolFailure::Process(PlatformError::new(
                PlatformOperation::ProcessSpawn,
                PlatformErrorKind::Io(std::io::ErrorKind::NotFound),
            )),
        );

        assert_goal_state_diagnostic_kind(process.diagnostics(), DiagnosticKind::LinkerExternalToolIoFailed);

        let unsupported = LinkOutcome::from_external_tool_failure(
            &plan,
            crate::ExternalToolFailure::Process(PlatformError::new(
                PlatformOperation::ProcessSpawn,
                PlatformErrorKind::Unsupported,
            )),
        );

        assert_goal_state_diagnostic_kind(unsupported.diagnostics(), DiagnosticKind::LinkerExternalToolContractFailed);

        let pipe = LinkOutcome::from_external_tool_failure(
            &plan,
            crate::ExternalToolFailure::OutputCapture {
                stream: crate::ExternalToolStream::StandardError,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        );

        assert_goal_state_diagnostic_kind(pipe.diagnostics(), DiagnosticKind::LinkerExternalToolIoFailed);
    }
}
