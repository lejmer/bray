use std::collections::BTreeSet;

use bray_bound_tree::BoundUnitKind;
use bray_diagnostics::DiagnosticMirValidationRule as Rule;
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::AnySymbolId;

use crate::{
    MirAggregateKind, MirAsyncOperation, MirBlockKind, MirCallArgument, MirCallTarget, MirOperation, MirOperationId,
    MirOperationKind, MirStorageKind, MirTaskTerminalState, MirUnit, MirValidationError, MirValidationSite, MirValueId,
};

use super::core::{validate_frame_retention, validate_frame_state, validate_runtime_role};
use super::host::validate_host_operation;
use super::place::{find_storage, find_value, validate_operand, validate_place, validate_storage_kind};

pub(super) fn validate_operation(
    unit: &MirUnit,
    block: crate::MirBlockId,
    block_kind: MirBlockKind,
    id: MirOperationId,
    operation: &MirOperation,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Operation(id);

    validate_operation_result(unit, site, operation)?;

    if !allows_operation(block_kind, operation.kind()) {
        return Err(site.error(Rule::OperationBlockKind).about(block));
    }

    if let Some(collection) = operation.kind().cleanup_collection() {
        for place in collection.places() {
            validate_place(unit, place, block, Some(id))?;
        }

        if let Some(retention) = collection.retention() {
            validate_frame_retention(unit, retention, site)?;
        }
    }

    match operation.kind() {
        MirOperationKind::AdmitOutgoing { owner, runtime } => {
            if let crate::MirOutgoingOwner::FrameFactory(callee) = owner {
                validate_operand(unit, callee, block, Some(id))?;
            }

            let role = match runtime.role() {
                RuntimeAbiRole::WaitingAdmission => RuntimeAbiRole::WaitingAdmission,
                _ => RuntimeAbiRole::OutgoingAdmission,
            };

            validate_runtime_role(unit, *runtime, role, site)?;
        }
        MirOperationKind::DischargeOutgoing { owner, runtime } => {
            if let crate::MirOutgoingOwner::FrameFactory(callee) = owner {
                validate_operand(unit, callee, block, Some(id))?;
            }

            let role = match runtime.role() {
                RuntimeAbiRole::WaitingDischarge => RuntimeAbiRole::WaitingDischarge,
                _ => RuntimeAbiRole::OutgoingDischarge,
            };

            validate_runtime_role(unit, *runtime, role, site)?;
        }
        MirOperationKind::AnonymousCallable(key) => {
            if matches!(
                key,
                crate::MirAnonymousCallableReference::Bound(key)
                    if key.kind() != BoundUnitKind::AnonymousCallable
            ) {
                return Err(site.error(Rule::AnonymousCallableKind));
            }
        }
        MirOperationKind::DeclaredCallable(_) => {}
        MirOperationKind::Store { destination, value, .. } => {
            validate_place(unit, destination, block, Some(id))?;

            if validate_operand(unit, value, block, Some(id))? != destination.ty() {
                return Err(site.error(Rule::StoreType));
            }
        }
        MirOperationKind::SuppressReport { report, incident, runtime } => {
            validate_place(unit, report, block, Some(id))?;
            validate_place(unit, incident, block, Some(id))?;

            if report.ty() != incident.ty() {
                return Err(site.error(Rule::SuppressReportType));
            }

            // Both reports may share a frame root, but the incident must be another slot.
            if report == incident {
                return Err(site.error(Rule::SuppressReportAliasing));
            }

            validate_runtime_role(unit, *runtime, RuntimeAbiRole::PanicReportSuppression, site)?;
        }
        MirOperationKind::ReportPanic { report, runtime } => {
            validate_place(unit, report, block, Some(id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::ReportConsumer, site)?;
        }
        MirOperationKind::Borrow { place, .. } => {
            validate_place(unit, place.target_owner().as_ref().unwrap_or(place), block, Some(id))?;
        }
        MirOperationKind::SliceLength(place)
        | MirOperationKind::Quiesce { place, .. }
        | MirOperationKind::ReleaseBuffer { place, .. }
        | MirOperationKind::ReleaseOwnedStorage { place, .. }
        | MirOperationKind::Cleanup { place, .. } => {
            validate_place(unit, place, block, Some(id))?;
        }
        MirOperationKind::Destroy { place, abandoned, .. } => {
            validate_place(unit, place, block, Some(id))?;

            if let Some(abandoned) = abandoned {
                validate_operand(unit, abandoned, block, Some(id))?;
            }
        }
        MirOperationKind::TraitView { operand, .. }
        | MirOperationKind::TraitViewMethod { operand, .. }
        | MirOperationKind::Unary { operand, .. }
        | MirOperationKind::NumericConversion { operand, .. } => {
            validate_operand(unit, operand, block, Some(id))?;
        }
        MirOperationKind::Convert { operand, conversion } => {
            if validate_operand(unit, operand, block, Some(id))? != conversion.source_type() {
                return Err(site.error(Rule::ConvertOperandType));
            }
        }
        MirOperationKind::NullableQuery(query) => {
            if validate_operand(unit, query.operand(), block, Some(id))? != query.operand_type() {
                return Err(site.error(Rule::NullableQueryOperandType));
            }
        }
        MirOperationKind::Binary { left, right, .. } => {
            validate_operand(unit, left, block, Some(id))?;
            validate_operand(unit, right, block, Some(id))?;
        }
        MirOperationKind::PatternProjection { subject, .. } => {
            validate_operand(unit, subject, block, Some(id))?;
        }
        MirOperationKind::PanicReport(cause) => match cause {
            crate::MirPanicCause::Message(message) | crate::MirPanicCause::ExplicitTestFailure(message) => {
                validate_operand(unit, message, block, Some(id))?;
            }
            crate::MirPanicCause::Assertion(message) => {
                if let Some(message) = message {
                    validate_operand(unit, message, block, Some(id))?;
                }
            }
            crate::MirPanicCause::MemoryLayoutSizeOverflow | crate::MirPanicCause::MemoryLayoutUnsupportedAlignment => {
            }
        },
        MirOperationKind::Aggregate(aggregate) => {
            let valid_arity = match aggregate.kind() {
                MirAggregateKind::Tuple | MirAggregateKind::Array => true,
                MirAggregateKind::Range => aggregate.operands().len() == 2,
                MirAggregateKind::RepeatedArray | MirAggregateKind::NullablePresent => aggregate.operands().len() == 1,
            };

            if !valid_arity {
                return Err(site.error(Rule::AggregateArity));
            }

            for operand in aggregate.operands() {
                validate_operand(unit, operand, block, Some(id))?;
            }
        }
        MirOperationKind::Construct(construction) => {
            validate_construction(unit, block, id, construction)?;
        }
        MirOperationKind::Call(call) => {
            validate_call(unit, block, id, call)?;
        }
        MirOperationKind::Memory(operation) => {
            super::memory::validate_memory_operation(unit, block, id, operation)?;
        }
        MirOperationKind::Text(operation) => {
            if operation.operands().len() != operation.operand_types().len() {
                return Err(site.error(Rule::TextOperandCount));
            }

            for (position, (operand, ty)) in operation.operands().iter().zip(operation.operand_types()).enumerate() {
                if validate_operand(unit, operand, block, Some(id))? != *ty {
                    return Err(site.error(Rule::TextOperandType).about_operand(position));
                }
            }
        }
        MirOperationKind::Async(asynchronous) => {
            validate_async_operation(unit, block, id, operation.result(), asynchronous)?;
        }
        MirOperationKind::Host(operation) => {
            validate_host_operation(unit, site, operation)?;
        }
    }

    Ok(())
}

fn allows_operation(block_kind: MirBlockKind, kind: &MirOperationKind) -> bool {
    match kind {
        MirOperationKind::Async(MirAsyncOperation::BroadcastInactiveFrame { .. }) => {
            block_kind == MirBlockKind::CleanupBroadcast
        }
        MirOperationKind::Async(
            MirAsyncOperation::ResolveInactiveFrame { .. }
            | MirAsyncOperation::QuiesceInactiveFrame { .. }
            | MirAsyncOperation::RunInactiveFrame { .. }
            | MirAsyncOperation::DestroyInactiveFrame { .. },
        ) => block_kind != MirBlockKind::CleanupBroadcast,
        MirOperationKind::Async(MirAsyncOperation::RequestTaskCancellation { .. }) => {
            block_kind != MirBlockKind::LifecycleResolution
        }
        MirOperationKind::Async(
            MirAsyncOperation::CreateFrame { .. }
            | MirAsyncOperation::ComposeAwaitedFrame { .. }
            | MirAsyncOperation::CommitAwaitedCompletion { .. }
            | MirAsyncOperation::ResolveTask { .. }
            | MirAsyncOperation::ReportCleanupIncident { .. }
            | MirAsyncOperation::DestroyTerminalTask { .. },
        ) => block_kind != MirBlockKind::CleanupBroadcast,
        MirOperationKind::Async(_) => block_kind == MirBlockKind::Ordinary,
        MirOperationKind::Host(_) => block_kind == MirBlockKind::Ordinary,
        MirOperationKind::ReleaseBuffer { .. }
        | MirOperationKind::ReleaseOwnedStorage { .. }
        | MirOperationKind::Quiesce { .. }
        | MirOperationKind::Destroy { .. } => block_kind != MirBlockKind::CleanupBroadcast,
        MirOperationKind::Cleanup { phase, .. } => match phase {
            crate::MirCleanupPhase::TaskCancellation => block_kind == MirBlockKind::CleanupBroadcast,
            crate::MirCleanupPhase::LifecycleResolution => block_kind != MirBlockKind::CleanupBroadcast,
        },
        MirOperationKind::AnonymousCallable(_)
        | MirOperationKind::DeclaredCallable(_)
        | MirOperationKind::Store { .. }
        | MirOperationKind::SuppressReport { .. }
        | MirOperationKind::ReportPanic { .. }
        | MirOperationKind::Borrow { .. }
        | MirOperationKind::SliceLength(_)
        | MirOperationKind::TraitView { .. }
        | MirOperationKind::TraitViewMethod { .. }
        | MirOperationKind::Unary { .. }
        | MirOperationKind::Binary { .. }
        | MirOperationKind::PatternProjection { .. }
        | MirOperationKind::Aggregate(_)
        | MirOperationKind::Construct(_)
        | MirOperationKind::Convert { .. }
        | MirOperationKind::NumericConversion { .. }
        | MirOperationKind::NullableQuery(_)
        | MirOperationKind::Call(_)
        | MirOperationKind::Memory(_)
        | MirOperationKind::Text(_)
        | MirOperationKind::AdmitOutgoing { .. }
        | MirOperationKind::DischargeOutgoing { .. }
        | MirOperationKind::PanicReport(_) => true,
    }
}

fn validate_operation_result(
    unit: &MirUnit,
    site: MirValidationSite,
    operation: &MirOperation,
) -> Result<(), MirValidationError> {
    let requires_result = matches!(
        operation.kind(),
        MirOperationKind::AnonymousCallable(_)
            | MirOperationKind::DeclaredCallable(_)
            | MirOperationKind::Borrow { .. }
            | MirOperationKind::SliceLength(_)
            | MirOperationKind::TraitView { .. }
            | MirOperationKind::TraitViewMethod { .. }
            | MirOperationKind::Unary { .. }
            | MirOperationKind::Binary { .. }
            | MirOperationKind::PatternProjection { .. }
            | MirOperationKind::Aggregate(_)
            | MirOperationKind::Construct(_)
            | MirOperationKind::Convert { .. }
            | MirOperationKind::NumericConversion { .. }
            | MirOperationKind::NullableQuery(_)
            | MirOperationKind::Call(_)
            | MirOperationKind::PanicReport(_)
            | MirOperationKind::Async(
                MirAsyncOperation::CreateFrame { .. }
                    | MirAsyncOperation::CommitAwaitedCompletion { completion: Some(_), .. }
                    | MirAsyncOperation::StartTask { .. }
                    | MirAsyncOperation::ObserveFrameCancellation
                    | MirAsyncOperation::ObserveCurrentRunCancellation { .. }
                    | MirAsyncOperation::ResolveTask { .. }
            )
    );

    let requires_result = requires_result
        || matches!(operation.kind(), MirOperationKind::Text(text) if text.result_type().is_some())
        || matches!(operation.kind(), MirOperationKind::Memory(memory) if memory.kind().produces_value());

    let rejects_result = matches!(
        operation.kind(),
        MirOperationKind::AdmitOutgoing { .. }
            | MirOperationKind::DischargeOutgoing { .. }
            | MirOperationKind::Store { .. }
            | MirOperationKind::SuppressReport { .. }
            | MirOperationKind::ReportPanic { .. }
            | MirOperationKind::ReleaseBuffer { .. }
            | MirOperationKind::ReleaseOwnedStorage { .. }
            | MirOperationKind::Quiesce { .. }
            | MirOperationKind::Destroy { .. }
            | MirOperationKind::Cleanup { .. }
            | MirOperationKind::Host(_)
            | MirOperationKind::Async(
                MirAsyncOperation::MoveInactiveFrame { .. }
                    | MirAsyncOperation::ResumeFrame { .. }
                    | MirAsyncOperation::ComposeAwaitedFrame { .. }
                    | MirAsyncOperation::CommitAwaitedCompletion { completion: None, .. }
                    | MirAsyncOperation::RequestTaskCancellation { .. }
                    | MirAsyncOperation::PublishTerminalState { .. }
                    | MirAsyncOperation::BroadcastInactiveFrame { .. }
                    | MirAsyncOperation::DestroyInactiveFrame { .. }
                    | MirAsyncOperation::ResolveInactiveFrame { .. }
                    | MirAsyncOperation::QuiesceInactiveFrame { .. }
                    | MirAsyncOperation::RunInactiveFrame { .. }
                    | MirAsyncOperation::ReportCleanupIncident { .. }
                    | MirAsyncOperation::DestroyTerminalTask { .. }
            )
    );

    let rejects_result = rejects_result
        || matches!(operation.kind(), MirOperationKind::Text(text) if text.result_type().is_none())
        || matches!(operation.kind(), MirOperationKind::Memory(memory) if !memory.kind().produces_value());

    let Some(result) = operation.result() else {
        if requires_result {
            return Err(site.error(Rule::OperationResultMissing));
        }

        return Ok(());
    };

    if rejects_result {
        return Err(site.error(Rule::OperationResultUnexpected).about(result));
    }

    let expected = match operation.kind() {
        MirOperationKind::Text(text) => text.result_type(),
        MirOperationKind::NullableQuery(query) => Some(query.result_type()),
        MirOperationKind::Convert { conversion, .. } => Some(conversion.target_type()),
        MirOperationKind::Call(call) => Some(call.result().ty()),
        MirOperationKind::Memory(memory) => memory.result_type(),
        MirOperationKind::Async(MirAsyncOperation::CreateFrame { initializer, .. }) => initializer.future_type(),
        _ => return Ok(()),
    };

    if expected != Some(find_value(unit, result, site)?.ty()) {
        return Err(site.error(Rule::OperationResultType).about(result));
    }

    Ok(())
}

fn validate_call(
    unit: &MirUnit,
    block: crate::MirBlockId,
    operation: MirOperationId,
    call: &crate::MirCall,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Operation(operation);

    if call.is_cleanup() && !matches!(call.target(), MirCallTarget::Direct(_) | MirCallTarget::Lifecycle { .. }) {
        return Err(site.error(Rule::CleanupCallTarget));
    }

    match call.target() {
        MirCallTarget::Lifecycle { role, .. } => {
            if !call.is_cleanup() {
                return Err(site.error(Rule::LifecycleCallCleanup));
            }

            if !matches!(call.result(), bray_bound_tree::BoundCallResult::LazyFuture(_)) {
                return Err(site.error(Rule::LifecycleCallResult));
            }

            if !matches!(
                role,
                crate::MirGeneratedLifecycleRole::Quiesce
                    | crate::MirGeneratedLifecycleRole::Cleanup(crate::MirCleanupPhase::LifecycleResolution)
                    | crate::MirGeneratedLifecycleRole::ReleaseBuffer
                    | crate::MirGeneratedLifecycleRole::Destroy(crate::MirDestructionDisposition::Dynamic)
            ) {
                return Err(site.error(Rule::LifecycleCallRole));
            }
        }
        MirCallTarget::Direct(reference) => {
            if let Some(contract) = call
                .contract()
                .and_then(bray_symbols::CallableContractTemplate::source_template)
                && contract.owner() != reference.instance().definition().callable_symbol()
            {
                return Err(site.error(Rule::CallContractOwner));
            }
        }
        MirCallTarget::Predicate(_) => {
            if !matches!(call.result(), bray_bound_tree::BoundCallResult::Immediate(_)) {
                return Err(site.error(Rule::PredicateCallResult));
            }
        }
        MirCallTarget::DefaultValue { owner, provider } => {
            let accepts_default = match owner {
                crate::MirDefaultOwner::Callable(_) => {
                    matches!(provider, bray_symbols::DefaultValueProvider::CallableParameter(_))
                }
                crate::MirDefaultOwner::Type { target, .. } => target.accepts_default(*provider),
            };

            if !accepts_default {
                return Err(site.error(Rule::DefaultValueProvider));
            }

            if !matches!(call.result(), bray_bound_tree::BoundCallResult::Immediate(_)) {
                return Err(site.error(Rule::DefaultValueCallResult));
            }
        }
        MirCallTarget::Runtime(reference) => {
            validate_runtime_role(unit, *reference, reference.role(), site)?;
        }
        MirCallTarget::Indirect { callee, .. } => {
            validate_operand(unit, callee, block, Some(operation))?;
        }
    }

    let deferred = call.phase_behaviors().map(|behaviors| behaviors.deferred_execution().is_some());

    match (call.result(), deferred) {
        (bray_bound_tree::BoundCallResult::Immediate(_), Some(true)) => {
            return Err(site.error(Rule::ImmediateCallWithDeferredExecution));
        }
        (bray_bound_tree::BoundCallResult::LazyFuture(_), Some(false)) => {
            return Err(site.error(Rule::LazyCallWithoutDeferredExecution));
        }
        (bray_bound_tree::BoundCallResult::Immediate(_) | bray_bound_tree::BoundCallResult::LazyFuture(_), _) => {}
    }

    let mut parameters = BTreeSet::new();
    let mut ordinals = BTreeSet::new();
    let mut saw_receiver = false;

    for (position, argument) in call.arguments().iter().enumerate() {
        match argument {
            MirCallArgument::Receiver { parameter, value } => {
                if saw_receiver {
                    return Err(site.error(Rule::CallReceiverRepeated).about_operand(position));
                }

                if !parameters.is_empty() {
                    return Err(site.error(Rule::CallReceiverAfterArgument).about_operand(position));
                }

                saw_receiver = true;
                validate_operand(unit, value, block, Some(operation))?;

                // The receiver comes first, so its parameter cannot repeat an earlier one.
                parameters.insert(AnySymbolId::from(*parameter));
            }
            MirCallArgument::Explicit { parameter, ordinal, value } => {
                if !ordinals.insert(*ordinal) {
                    return Err(site.error(Rule::CallOrdinalDuplicate).about_operand(position));
                }

                validate_operand(unit, value, block, Some(operation))?;

                if let Some(parameter) = parameter
                    && !parameters.insert(AnySymbolId::from(*parameter))
                {
                    return Err(site.error(Rule::CallParameterDuplicate).about_operand(position));
                }
            }
        }
    }

    Ok(())
}

fn validate_construction(
    unit: &MirUnit,
    block: crate::MirBlockId,
    operation: MirOperationId,
    construction: &crate::MirConstruction,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Operation(operation);

    let mut inputs = BTreeSet::new();
    let mut ordinals = BTreeSet::new();

    for (position, supplied) in construction.inputs().iter().enumerate() {
        let input = supplied.input();

        if !construction.target().accepts_input(input) {
            return Err(site.error(Rule::ConstructionInputAccepted).about_operand(position));
        }

        if !inputs.insert(input) {
            return Err(site.error(Rule::ConstructionInputDuplicate).about_operand(position));
        }

        if !ordinals.insert(supplied.ordinal()) {
            return Err(site.error(Rule::ConstructionOrdinalDuplicate).about_operand(position));
        }

        validate_operand(unit, supplied.value(), block, Some(operation))?;
    }

    if ordinals
        .iter()
        .enumerate()
        .any(|(expected, actual)| u32::try_from(expected) != Ok(*actual))
    {
        return Err(site.error(Rule::ConstructionOrdinalGap));
    }

    Ok(())
}

fn validate_async_operation(
    unit: &MirUnit,
    block: crate::MirBlockId,
    operation_id: MirOperationId,
    result: Option<MirValueId>,
    operation: &MirAsyncOperation,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Operation(operation_id);

    match operation {
        MirAsyncOperation::CreateFrame { initializer, .. } => {
            validate_frame_initializer(unit, block, operation_id, initializer)?;
        }
        MirAsyncOperation::MoveInactiveFrame { source, destination, .. } => {
            validate_place(unit, source, block, Some(operation_id))?;
            validate_place(unit, destination, block, Some(operation_id))?;

            validate_storage_kind(unit, source.storage(), MirStorageKind::InactiveFrame, site)?;
            validate_storage_kind(unit, destination.storage(), MirStorageKind::InactiveFrame, site)?;
        }
        MirAsyncOperation::ResumeFrame { frame, state, storage, runtime } => {
            validate_current_frame(unit, *frame, site)?;
            validate_frame_state(unit, *state, site)?;
            validate_storage_kind(unit, *storage, MirStorageKind::CurrentFrame, site)?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::FrameResume, site)?;
        }
        MirAsyncOperation::ComposeAwaitedFrame { parent, resume_state, frame, composition, .. } => {
            if let Some(completion) = composition.completion() {
                validate_storage_kind(unit, completion, MirStorageKind::Temporary, site)?;
            }

            validate_current_frame(unit, *parent, site)?;
            validate_frame_state(unit, *resume_state, site)?;
            validate_operand(unit, frame, block, Some(operation_id))?;
        }
        MirAsyncOperation::CommitAwaitedCompletion { completion, .. } => {
            if let Some(completion) = completion {
                validate_storage_kind(unit, *completion, MirStorageKind::Temporary, site)?;

                let result = result.expect("operation result validation requires a stored awaited completion result");

                if find_value(unit, result, site)?.ty() != find_storage(unit, *completion, site)?.ty() {
                    return Err(site.error(Rule::AwaitedCompletionType).about(*completion));
                }
            }
        }
        MirAsyncOperation::StartTask { value, allocation, start, .. } => {
            validate_operand(unit, value, block, Some(operation_id))?;

            validate_runtime_role(unit, *allocation, RuntimeAbiRole::TaskAllocation, site)?;
            validate_runtime_role(unit, *start, RuntimeAbiRole::TaskStart, site)?;
        }
        MirAsyncOperation::RequestTaskCancellation { task, runtime } => {
            validate_place(unit, task, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::TaskCancellationRequest, site)?;
        }
        MirAsyncOperation::ObserveFrameCancellation => {
            if unit.frame_descriptor().is_none() {
                return Err(site.error(Rule::FrameConstructWithoutLayout));
            }
        }
        MirAsyncOperation::ObserveCurrentRunCancellation { runtime } => {
            let role = if runtime.role() == RuntimeAbiRole::CurrentRunCancellationDelivery {
                RuntimeAbiRole::CurrentRunCancellationDelivery
            } else {
                RuntimeAbiRole::CurrentRunCancellationObservation
            };

            validate_runtime_role(unit, *runtime, role, site)?;
        }
        MirAsyncOperation::ResolveTask { task, runtime, .. } => {
            validate_place(unit, task, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::TaskResolution, site)?;
        }
        MirAsyncOperation::PublishTerminalState { state, runtime } => {
            validate_terminal_state(unit, block, operation_id, state)?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::TerminalPublication, site)?;
        }
        MirAsyncOperation::BroadcastInactiveFrame { frame, runtime } => {
            validate_operand(unit, frame, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::InactiveFrameBroadcast, site)?;
        }
        MirAsyncOperation::ResolveInactiveFrame { frame, runtime } => {
            validate_operand(unit, frame, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::InactiveFrameResolution, site)?;
        }
        MirAsyncOperation::QuiesceInactiveFrame { frame, runtime } => {
            validate_operand(unit, frame, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::InactiveFrameQuiescence, site)?;
        }
        MirAsyncOperation::RunInactiveFrame { frame, runtime } => {
            validate_operand(unit, frame, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::InactiveFrameExecution, site)?;
        }
        MirAsyncOperation::DestroyInactiveFrame { frame, runtime } => {
            validate_operand(unit, frame, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::InactiveFrameDestruction, site)?;
        }
        MirAsyncOperation::ReportCleanupIncident { incident, runtime, .. } => {
            validate_place(unit, incident, block, Some(operation_id))?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::CleanupIncidentConsumer, site)?;
        }
        MirAsyncOperation::DestroyTerminalTask { task } => {
            validate_operand(unit, task, block, Some(operation_id))?;
        }
    }

    Ok(())
}

fn validate_frame_initializer(
    unit: &MirUnit,
    block: crate::MirBlockId,
    operation: MirOperationId,
    initializer: &crate::MirFrameInitializer,
) -> Result<(), MirValidationError> {
    match initializer {
        crate::MirFrameInitializer::Callable(call) => validate_call(unit, block, operation, call),
        crate::MirFrameInitializer::TaskObservation { task, runtime, .. } => {
            validate_operand(unit, task, block, Some(operation))?;

            validate_runtime_role(
                unit,
                *runtime,
                RuntimeAbiRole::TaskObservationCreation,
                MirValidationSite::Operation(operation),
            )
        }
    }
}

fn validate_terminal_state(
    unit: &MirUnit,
    block: crate::MirBlockId,
    operation: MirOperationId,
    state: &MirTaskTerminalState,
) -> Result<(), MirValidationError> {
    if unit.kind().protected_frame().is_none() {
        return Err(MirValidationSite::Operation(operation).error(Rule::TerminalStateOutsideFrame));
    }

    for operand in state.operands() {
        validate_operand(unit, operand, block, Some(operation))?;
    }

    Ok(())
}

fn validate_current_frame(
    unit: &MirUnit,
    frame: bray_runtime_interface::ProtectedAsyncFrameId,
    site: MirValidationSite,
) -> Result<(), MirValidationError> {
    if unit.kind().protected_frame() != Some(frame) {
        return Err(site.error(Rule::ForeignFrame));
    }

    Ok(())
}
#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        CheckedMemoryOperationKind, InlineAssemblyContract, MemoryAddressKind, MemoryCopyKind, MemoryLayoutQueryKind,
        MemoryOffsetUnit, MemoryReadKind,
    };

    use crate::test_support::{test_constant_value, test_other_type, test_type};

    #[test]
    fn memory_operation_shapes_cover_every_explicit_family() {
        let ty = test_type();
        let other = test_other_type();
        let constant = test_constant_value();

        let assembly = InlineAssemblyContract::try_new(
            constant,
            constant,
            constant,
            constant,
            constant,
            [None; bray_bound_tree::MAX_INLINE_ASSEMBLY_OPERANDS],
            0,
            "",
            "",
        )
        .unwrap_or_else(|error| panic!("test assembly contract must validate: {error:?}"));

        let cases = [
            (CheckedMemoryOperationKind::UninitNew { element: ty }, 0, true),
            (
                CheckedMemoryOperationKind::UninitPointer { kind: MemoryAddressKind::Shared, element: ty },
                1,
                true,
            ),
            (CheckedMemoryOperationKind::UninitWrite { element: ty }, 2, true),
            (CheckedMemoryOperationKind::UninitAssumeInitialized { element: ty }, 1, true),
            (CheckedMemoryOperationKind::UninitMove { element: ty }, 1, true),
            (
                CheckedMemoryOperationKind::BorrowFrom { kind: MemoryAddressKind::Mutable, pointee: ty },
                2,
                true,
            ),
            (
                CheckedMemoryOperationKind::Address { kind: MemoryAddressKind::Shared, pointee: ty },
                1,
                true,
            ),
            (CheckedMemoryOperationKind::Null { pointee: ty }, 0, true),
            (CheckedMemoryOperationKind::IsNull { pointee: ty }, 1, true),
            (
                CheckedMemoryOperationKind::Offset { unit: MemoryOffsetUnit::Element, pointee: ty },
                2,
                true,
            ),
            (CheckedMemoryOperationKind::Reinterpret { source: ty, target: other }, 1, true),
            (
                CheckedMemoryOperationKind::Read { pointee: ty, kind: MemoryReadKind::Move },
                1,
                true,
            ),
            (CheckedMemoryOperationKind::Write { pointee: ty }, 2, false),
            (
                CheckedMemoryOperationKind::Copy { pointee: ty, kind: MemoryCopyKind::NonOverlapping },
                3,
                false,
            ),
            (
                CheckedMemoryOperationKind::LayoutQuery { ty, kind: MemoryLayoutQueryKind::Size },
                0,
                true,
            ),
            (
                CheckedMemoryOperationKind::LayoutQuery { ty, kind: MemoryLayoutQueryKind::Layout },
                1,
                true,
            ),
            (CheckedMemoryOperationKind::RawAllocate, 2, true),
            (CheckedMemoryOperationKind::RawDeallocate, 3, false),
            (CheckedMemoryOperationKind::Allocate, 1, true),
            (CheckedMemoryOperationKind::Deallocate, 1, false),
            (CheckedMemoryOperationKind::RawBufferCapacity, 1, true),
            (CheckedMemoryOperationKind::RawBufferInitializedCount, 1, true),
            (CheckedMemoryOperationKind::RawBufferPointer, 1, true),
            (CheckedMemoryOperationKind::RawBufferInitializedSlice, 1, true),
            (CheckedMemoryOperationKind::RawBufferInitializedSliceMut, 1, true),
            (CheckedMemoryOperationKind::RawBufferSparePointer { element: ty }, 1, true),
            (CheckedMemoryOperationKind::RawBufferRelocate { element: ty }, 2, false),
            (CheckedMemoryOperationKind::RawBufferSetInitializedCount, 2, false),
            (CheckedMemoryOperationKind::RawBufferRelease { element: ty }, 1, false),
            (CheckedMemoryOperationKind::RawBufferReplace { element: ty }, 2, false),
            (CheckedMemoryOperationKind::ByteBufferFill, 3, false),
            (CheckedMemoryOperationKind::ByteBufferRead, 2, true),
            (CheckedMemoryOperationKind::SequenceLength, 1, true),
            (
                CheckedMemoryOperationKind::VolatileRead {
                    pointee: ty,
                    address_space: bray_bound_tree::VolatileAddressSpace::Host,
                    kind: MemoryReadKind::Copy,
                },
                1,
                true,
            ),
            (
                CheckedMemoryOperationKind::VolatileWrite {
                    pointee: ty,
                    address_space: bray_bound_tree::VolatileAddressSpace::Host,
                },
                2,
                false,
            ),
            (CheckedMemoryOperationKind::ExposeAddress { pointee: ty }, 1, true),
            (CheckedMemoryOperationKind::FromExposedAddress { pointee: ty }, 1, true),
            (
                CheckedMemoryOperationKind::CompareAddress {
                    pointee: ty,
                    comparison: bray_bound_tree::PointerAddressComparison::Equal,
                },
                2,
                true,
            ),
            (
                CheckedMemoryOperationKind::Fence {
                    compiler_only: true,
                    order: bray_bound_tree::MemoryOrder::SequentiallyConsistent,
                },
                0,
                false,
            ),
            (CheckedMemoryOperationKind::CatastrophicAbort, 0, false),
            (CheckedMemoryOperationKind::DebuggerTrap, 0, false),
            (CheckedMemoryOperationKind::UnreachableTermination, 0, false),
            (CheckedMemoryOperationKind::SpinLoopHint, 0, false),
            (CheckedMemoryOperationKind::TargetFeatureEnabled { feature: constant }, 0, true),
            (
                CheckedMemoryOperationKind::InlineAssembly {
                    inputs: ty,
                    output: Some(ty),
                    labels: None,
                    contract: assembly.into(),
                },
                1,
                true,
            ),
            (
                CheckedMemoryOperationKind::InlineAssembly {
                    inputs: ty,
                    output: None,
                    labels: None,
                    contract: assembly.into(),
                },
                1,
                false,
            ),
        ];

        for (kind, operands, produces_value) in cases {
            assert_eq!(kind.operand_count(), operands);
            assert_eq!(kind.produces_value(), produces_value);
        }
    }
}
