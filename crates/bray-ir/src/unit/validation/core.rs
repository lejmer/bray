use bray_diagnostics::DiagnosticMirValidationRule as Rule;
use bray_runtime_interface::RuntimeAbiRole;

use crate::{
    MirBlockId, MirBlockKind, MirHostOperation, MirOperationKind, MirStorageKind, MirUnit, MirUnitKind,
    MirValidationError, MirValidationSite, MirValidationSubject, MirValueId, MirValueOrigin,
};

use super::control::validate_terminator;
use super::operation::validate_operation;
use super::place::{find_block, find_operation, find_storage, find_value};

pub(in crate::unit) fn validate_unit(unit: &MirUnit) -> Result<(), MirValidationError> {
    let entry = find_block(unit, unit.entry(), MirValidationSite::Unit)?;

    if entry.kind() != MirBlockKind::Ordinary {
        return Err(MirValidationSite::Block(unit.entry()).error(Rule::EntryBlockKind));
    }

    validate_frame_descriptor(unit)?;
    validate_cleanup_continuation(unit)?;
    validate_value_definitions(unit)?;
    validate_blocks(unit)?;
    validate_host_sequence(unit)?;

    Ok(())
}

fn validate_cleanup_continuation(unit: &MirUnit) -> Result<(), MirValidationError> {
    let Some(continuation) = unit.cleanup_continuation() else {
        return Ok(());
    };

    let site = MirValidationSite::Unit;

    if !matches!(unit.kind(), MirUnitKind::Synchronous) {
        return Err(site.error(Rule::CleanupContinuationUnitKind));
    }

    if !matches!(
        find_storage(unit, continuation.context(), site)?.kind(),
        MirStorageKind::Parameter(1)
    ) {
        return Err(site.error(Rule::CleanupContinuationContext).about(continuation.context()));
    }

    if continuation.selector().storage() != continuation.context() {
        return Err(site
            .error(Rule::CleanupSelectorStorage)
            .about(continuation.selector().storage()));
    }

    if !matches!(continuation.selector().projections(), [first, second]
        if matches!(first.kind(), crate::MirProjectionKind::Dereference)
            && matches!(second.kind(), crate::MirProjectionKind::TupleField(_)))
    {
        return Err(site.error(Rule::CleanupSelectorProjection));
    }

    if continuation.entries().is_empty() {
        return Err(site.error(Rule::CleanupContinuationEmpty));
    }

    let mut entries = std::collections::BTreeSet::new();

    for cleanup in continuation.entries() {
        if !matches!(
            find_block(unit, cleanup.handoff(), site)?.terminator().kind(),
            crate::MirTerminatorKind::Return { value: None, .. }
        ) {
            return Err(site.error(Rule::CleanupHandoffReturn).about(cleanup.handoff()));
        }

        for entry in cleanup.targets() {
            find_block(unit, entry, site)?;

            if entry == unit.entry() {
                return Err(site.error(Rule::CleanupTargetEntry).about(entry));
            }

            if !entries.insert(entry) {
                return Err(site.error(Rule::CleanupTargetDuplicate).about(entry));
            }
        }
    }

    Ok(())
}

fn validate_host_sequence(unit: &MirUnit) -> Result<(), MirValidationError> {
    let MirUnitKind::ExecutableHost(host) = unit.kind() else {
        return Ok(());
    };

    let operations = unit.operations().iter().map(crate::MirOperation::kind).collect::<Vec<_>>();

    // Positions in the host's operation table address the failing operation.
    let at = |position: usize| {
        let slot = crate::id::compact_slot(position).expect("host operation positions fit the operation table");

        MirValidationSite::Operation(crate::MirOperationId::from_slot(unit.unit(), slot))
    };

    let Some((shutdown, preceding)) = operations.split_last() else {
        return Err(MirValidationSite::Unit.error(Rule::HostShutdownLast));
    };

    if !matches!(shutdown, MirOperationKind::Host(MirHostOperation::StructuredShutdown { .. })) {
        return Err(at(preceding.len()).error(Rule::HostShutdownLast));
    }

    let selects_entries = host.requirements().requires_role(RuntimeAbiRole::TestEntrySelection);

    let mut position = 0;

    for role in [
        RuntimeAbiRole::RuntimeInitialization,
        RuntimeAbiRole::MainThreadLaneStartup,
        RuntimeAbiRole::ExecutionWorkersStartup,
        RuntimeAbiRole::ExecutionDeadlinesStartup,
    ] {
        if host.requirements().requires_role(role) {
            if !matches!(
                preceding.get(position),
                Some(MirOperationKind::Host(MirHostOperation::InitializeRuntime { runtime }))
                    if runtime.role() == role
            ) {
                return Err(at(position).error(Rule::HostRuntimeInitialization).about(role));
            }

            position += 1;
        }
    }

    if !matches!(
        preceding.get(position),
        Some(MirOperationKind::Host(MirHostOperation::BeginProductEntry))
    ) {
        return Err(at(position).error(Rule::HostProductEntry));
    }

    position += 1;

    position += preceding[position..].partition_point(|operation| {
        matches!(operation, MirOperationKind::Host(MirHostOperation::MaterializeStatic { .. }))
    });

    let operations_per_entry = if selects_entries {
        4_usize
    } else {
        3_usize
    };

    let entry_operation_count = operations_per_entry
        .checked_mul(host.entries().len())
        .expect("host entry operation count fits the operation table");

    if preceding.len() - position < entry_operation_count + 2 {
        return Err(MirValidationSite::Unit.error(Rule::HostEntryCount));
    }

    for expected in 0..host.entries().len() {
        let start = position + expected * operations_per_entry;

        let subject =
            MirValidationSubject::HostEntry(u32::try_from(expected).expect("host entry positions fit the entry table"));

        let mut entry_start = start;

        if selects_entries {
            let Some(MirOperationKind::Host(MirHostOperation::SelectTestEntry { entry, .. })) = preceding.get(start)
            else {
                return Err(at(start).error(Rule::HostTestEntrySelection).about(subject));
            };

            if usize::try_from(entry.slot()) != Ok(expected) {
                return Err(at(start).error(Rule::HostEntryOutOfOrder).about(subject));
            }

            entry_start += 1;
        }

        let [
            MirOperationKind::Host(MirHostOperation::ExecuteRoot { entry: executed, .. }),
            MirOperationKind::Host(MirHostOperation::ObserveRootTerminal { entry: observed, .. }),
            MirOperationKind::Host(MirHostOperation::ResolveRootTerminal { entry: resolved, .. }),
        ] = &preceding[entry_start..entry_start + 3]
        else {
            return Err(at(entry_start).error(Rule::HostEntrySequence).about(subject));
        };

        for (offset, entry) in [executed, observed, resolved].into_iter().enumerate() {
            if usize::try_from(entry.slot()) != Ok(expected) {
                return Err(at(entry_start + offset).error(Rule::HostEntryOutOfOrder).about(subject));
            }
        }
    }

    let cleanup = position + entry_operation_count;

    if !matches!(
        &preceding[cleanup..],
        [
            MirOperationKind::Host(MirHostOperation::BeginStaticCleanup),
            MirOperationKind::Host(MirHostOperation::ReportCleanupIncidents { .. }),
        ]
    ) {
        return Err(at(cleanup).error(Rule::HostStaticCleanup));
    }

    Ok(())
}

fn validate_frame_descriptor(unit: &MirUnit) -> Result<(), MirValidationError> {
    let mut completions = unit
        .storages_with_ids()
        .filter(|(_, storage)| matches!(storage.kind(), MirStorageKind::FrameCompletion));

    let site = MirValidationSite::Unit;

    let descriptor = match (unit.kind(), unit.frame_descriptor()) {
        (MirUnitKind::ProtectedAsyncFrame(frame), Some(descriptor)) => {
            if descriptor.frame() != *frame {
                return Err(site.error(Rule::FrameDescriptorFrame));
            }

            if descriptor.abi_version() != unit.target().runtime_abi() {
                return Err(site.error(Rule::FrameDescriptorRuntimeVersion));
            }

            descriptor
        }
        (MirUnitKind::ProtectedAsyncFrame(_), None) => {
            return Err(site.error(Rule::ProtectedFrameWithoutLayout));
        }
        (MirUnitKind::Synchronous | MirUnitKind::ExecutableHost(_), Some(_)) => {
            return Err(site.error(Rule::FrameDescriptorUnexpected));
        }
        (MirUnitKind::Synchronous | MirUnitKind::ExecutableHost(_), None) => {
            if let Some((storage, _)) = completions.next() {
                return Err(MirValidationSite::Storage(storage).error(Rule::FrameCompletionWithoutDescriptor));
            }

            if let MirUnitKind::ExecutableHost(host) = unit.kind()
                && host.abi_version() != unit.target().runtime_abi()
            {
                return Err(site.error(Rule::HostRuntimeVersion));
            }

            return Ok(());
        }
    };

    match (descriptor.completion_state(), completions.next()) {
        (Some(state), Some((storage, value))) => {
            let storage_site = MirValidationSite::Storage(storage);

            let retention = descriptor
                .states()
                .iter()
                .find(|entry| entry.state() == state)
                .ok_or_else(|| site.error(Rule::UnknownFrameState).about(state))?
                .retention();

            if !retention.is_completion_cleanup() {
                return Err(storage_site.error(Rule::FrameCompletionCleanup).about(state));
            }

            if value.ty() != descriptor.result_type() {
                return Err(storage_site.error(Rule::FrameCompletionType));
            }

            if !retention.initialized_storages().contains(&storage) {
                return Err(storage_site.error(Rule::FrameCompletionRetention).about(state));
            }
        }
        (None, None) => {}
        (Some(state), None) => return Err(site.error(Rule::CompletionStateWithoutStorage).about(state)),
        (None, Some((storage, _))) => {
            return Err(MirValidationSite::Storage(storage).error(Rule::CompletionStorageWithoutState));
        }
    }

    if let Some((storage, _)) = completions.next() {
        return Err(MirValidationSite::Storage(storage).error(Rule::FrameCompletionDuplicate));
    }

    for state in descriptor.states() {
        let state_site = MirValidationSite::FrameState(state.state());

        find_block(unit, state.entry(), state_site)?;

        validate_frame_retention(unit, state.retention(), state_site)?;
    }

    Ok(())
}

pub(super) fn validate_frame_retention(
    unit: &MirUnit,
    retention: &crate::MirFrameRetention,
    site: MirValidationSite,
) -> Result<(), MirValidationError> {
    let Some(descriptor) = unit.frame_descriptor() else {
        return Err(site.error(Rule::FrameConstructWithoutLayout));
    };

    if retention.is_completion_cleanup() && descriptor.completion_state().is_none() {
        return Err(site.error(Rule::RetentionCompletionCleanup));
    }

    find_block(unit, retention.broadcast(), site)?;

    for storage in retention.initialized_storages() {
        find_storage(unit, *storage, site)?;
    }

    Ok(())
}

fn validate_value_definitions(unit: &MirUnit) -> Result<(), MirValidationError> {
    for (index, value) in unit.values().iter().enumerate() {
        let id = MirValueId::from_slot(unit.unit(), compact_slot(index));

        let site = MirValidationSite::Value(id);

        match value.origin() {
            MirValueOrigin::BlockParameter(block) => {
                if !find_block(unit, block, site)?.parameters().contains(&id) {
                    return Err(site.error(Rule::ValueOriginBlockParameter).about(block));
                }
            }
            MirValueOrigin::Operation(operation) => {
                if find_operation(unit, operation, site)?.result() != Some(id) {
                    return Err(site.error(Rule::ValueOriginOperation).about(operation));
                }
            }
        }
    }

    Ok(())
}

fn validate_blocks(unit: &MirUnit) -> Result<(), MirValidationError> {
    let mut seen_operations = vec![false; unit.operations().len()];

    for (index, block) in unit.blocks().iter().enumerate() {
        let id = MirBlockId::from_slot(unit.unit(), compact_slot(index));

        let site = MirValidationSite::Block(id);

        for parameter in block.parameters() {
            find_value(unit, *parameter, site)?;
        }

        for operation_id in block.operations() {
            let operation = find_operation(unit, *operation_id, site)?;

            let seen = &mut seen_operations[operation_id.to_index().expect("a found operation has a local index")];

            if *seen {
                return Err(MirValidationSite::Operation(*operation_id)
                    .error(Rule::OperationListedTwice)
                    .about(id));
            }

            *seen = true;

            validate_operation(unit, id, block.kind(), *operation_id, operation)?;
        }

        validate_terminator(unit, id, block)?;
    }

    if let Some(unlisted) = seen_operations.iter().position(|seen| !seen) {
        let operation = crate::MirOperationId::from_slot(unit.unit(), compact_slot(unlisted));

        return Err(MirValidationSite::Operation(operation).error(Rule::OperationUnlisted));
    }

    Ok(())
}

fn compact_slot(index: usize) -> u32 {
    crate::id::compact_slot(index).expect("unit tables fit their compact identities")
}

pub(super) fn validate_frame_state(
    unit: &MirUnit,
    state: crate::MirFrameStateId,
    site: MirValidationSite,
) -> Result<(), MirValidationError> {
    let Some(descriptor) = unit.frame_descriptor() else {
        return Err(site.error(Rule::FrameConstructWithoutLayout));
    };

    if !descriptor.states().iter().any(|candidate| candidate.state() == state) {
        return Err(site.error(Rule::UnknownFrameState).about(state));
    }

    Ok(())
}

pub(super) fn validate_runtime_role(
    unit: &MirUnit,
    runtime: crate::MirRuntimeReference,
    expected: RuntimeAbiRole,
    site: MirValidationSite,
) -> Result<(), MirValidationError> {
    if runtime.abi_version() != unit.target().runtime_abi() {
        return Err(site.error(Rule::RuntimeVersionMismatch).about(runtime.role()));
    }

    if runtime.role() != expected {
        return Err(site.error(Rule::RuntimeRoleMismatch).about(runtime.role()));
    }

    Ok(())
}
