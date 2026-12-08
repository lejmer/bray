use bray_bound_tree::BoundUnitKind;
use bray_diagnostics::DiagnosticMirValidationRule as Rule;
use bray_runtime_interface::RuntimeAbiRole;

use crate::{MirHostOperation, MirUnit, MirValidationError, MirValidationSite, MirValidationSubject};

use super::core::validate_runtime_role;
use super::place::find_storage;

pub(super) fn validate_host_operation(
    unit: &MirUnit,
    site: MirValidationSite,
    host_operation: &MirHostOperation,
) -> Result<(), MirValidationError> {
    let crate::MirUnitKind::ExecutableHost(host) = unit.kind() else {
        return Err(site.error(Rule::HostOperationOutsideHost));
    };

    let unknown_entry = |entry: bray_runtime_interface::ExecutableHostEntryId| {
        site.error(Rule::UnknownHostEntry)
            .about(MirValidationSubject::HostEntry(entry.slot()))
    };

    match host_operation {
        MirHostOperation::InitializeRuntime { runtime } => {
            if !matches!(
                runtime.role(),
                RuntimeAbiRole::RuntimeInitialization
                    | RuntimeAbiRole::MainThreadLaneStartup
                    | RuntimeAbiRole::ExecutionWorkersStartup
                    | RuntimeAbiRole::ExecutionDeadlinesStartup
            ) {
                return Err(site.error(Rule::HostInitializationRole).about(runtime.role()));
            }

            validate_runtime_role(unit, *runtime, runtime.role(), site)
        }
        MirHostOperation::MaterializeStatic { place } => {
            if !matches!(
                find_storage(unit, place.storage(), site)?.kind(),
                crate::MirStorageKind::Static(_)
            ) {
                return Err(site.error(Rule::StorageKindMismatch).about(place.storage()));
            }

            Ok(())
        }
        MirHostOperation::SelectTestEntry { entry, runtime } => {
            if host.entry(*entry).is_none() {
                return Err(unknown_entry(*entry));
            }

            if !host.requirements().requires_role(RuntimeAbiRole::TestEntrySelection) {
                return Err(site.error(Rule::HostTestSelectionNotRequired));
            }

            validate_runtime_role(unit, *runtime, RuntimeAbiRole::TestEntrySelection, site)
        }
        MirHostOperation::ExecuteRoot { entry, root, execution, runtime } => {
            let contract_entry = host.entry(*entry).ok_or_else(|| unknown_entry(*entry))?;

            if root.kind() != BoundUnitKind::CallableBody {
                return Err(site.error(Rule::HostRootKind));
            }

            if *execution != contract_entry.root() {
                return Err(site
                    .error(Rule::HostRootExecutionMode)
                    .about(MirValidationSubject::HostEntry(entry.slot())));
            }

            let role = if *execution == bray_runtime_interface::RootExecution::Synchronous
                && host.requirements().requires_role(RuntimeAbiRole::SynchronousRootExecution)
            {
                RuntimeAbiRole::SynchronousRootExecution
            } else {
                RuntimeAbiRole::RootExecution
            };

            validate_runtime_role(unit, *runtime, role, site)
        }
        MirHostOperation::ObserveRootTerminal { entry, runtime } => {
            host.entry(*entry).ok_or_else(|| unknown_entry(*entry))?;

            validate_runtime_role(unit, *runtime, RuntimeAbiRole::RootTerminalObservation, site)
        }
        MirHostOperation::ResolveRootTerminal { entry, error, completion, panic, entry_failure } => {
            let contract_entry = host.entry(*entry).ok_or_else(|| unknown_entry(*entry))?;

            let expected_error = match contract_entry.result() {
                bray_runtime_interface::ExecutableEntryResult::Fallible { error, .. } => Some(error),
                bray_runtime_interface::ExecutableEntryResult::Unit
                | bray_runtime_interface::ExecutableEntryResult::I32 => None,
            };

            if *error != expected_error {
                return Err(site.error(Rule::HostEntryErrorType));
            }

            validate_runtime_role(unit, *completion, RuntimeAbiRole::RootCompletionResolution, site)?;
            validate_runtime_role(unit, *panic, RuntimeAbiRole::PanicReporting, site)?;

            validate_runtime_role(unit, *entry_failure, RuntimeAbiRole::EntryFailureReporting, site)
        }
        MirHostOperation::BeginProductEntry | MirHostOperation::BeginStaticCleanup => Ok(()),
        MirHostOperation::ReportCleanupIncidents { runtime } => {
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::CleanupIncidentReporting, site)
        }
        MirHostOperation::StructuredShutdown { execution, runtime } => {
            match (execution, host.requirements().requires_role(RuntimeAbiRole::ExecutionShutdown)) {
                (None, true) => return Err(site.error(Rule::HostExecutionShutdownMissing)),
                (Some(_), false) => return Err(site.error(Rule::HostExecutionShutdownNotRequired)),
                (None, false) | (Some(_), true) => {}
            }

            if let Some(execution) = execution {
                validate_runtime_role(unit, *execution, RuntimeAbiRole::ExecutionShutdown, site)?;
            }

            validate_runtime_role(unit, *runtime, RuntimeAbiRole::StructuredShutdown, site)
        }
    }
}
