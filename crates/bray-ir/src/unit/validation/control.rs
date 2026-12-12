use std::collections::BTreeSet;

use bray_diagnostics::DiagnosticMirValidationRule as Rule;
use bray_runtime_interface::RuntimeAbiRole;

use crate::{
    MirBlock, MirBlockId, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge, MirStorageId, MirTerminatorKind,
    MirUnit, MirValidationError, MirValidationSite,
};

use super::core::{validate_frame_state, validate_runtime_role};
use super::place::{find_block, find_value, validate_operand, validate_place};

pub(super) fn validate_terminator(
    unit: &MirUnit,
    block_id: MirBlockId,
    block: &MirBlock,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Terminator(block_id);

    match block.terminator().kind() {
        MirTerminatorKind::Goto(edge) => validate_goto_edge(unit, block_id, block.kind(), edge)?,
        MirTerminatorKind::Branch { condition, then_edge, else_edge } => {
            validate_operand(unit, condition, block_id, None)?;
            validate_local_edge(unit, block_id, block.kind(), then_edge)?;
            validate_local_edge(unit, block_id, block.kind(), else_edge)?;
        }
        MirTerminatorKind::PatternBranch { subject, matched, unmatched, .. } => {
            validate_operand(unit, subject, block_id, None)?;
            validate_local_edge(unit, block_id, block.kind(), matched)?;
            validate_local_edge(unit, block_id, block.kind(), unmatched)?;
        }
        MirTerminatorKind::RangeIterate { cursor, element_type, item, exhausted, .. } => {
            validate_place(unit, cursor, block_id, None)?;
            validate_iteration_item(unit, site, *item, *element_type)?;
            validate_edge_to(unit, block_id, exhausted, |kind| kind == MirBlockKind::Ordinary)?;
        }
        MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
            validate_operand(unit, discriminant, block_id, None)?;

            let mut values = BTreeSet::new();

            for (position, case) in cases.iter().enumerate() {
                if !values.insert(case.value()) {
                    return Err(site.error(Rule::SwitchCaseDuplicate).about_case(position));
                }

                validate_local_edge(unit, block_id, block.kind(), case.edge())?;
            }

            validate_local_edge(unit, block_id, block.kind(), otherwise)?;
        }
        MirTerminatorKind::InlineAssembly(assembly) => {
            validate_inline_assembly(unit, block_id, assembly)?;
        }
        MirTerminatorKind::Return { value, report } => {
            if report.is_some() && unit.kind().protected_frame().is_some() {
                return Err(site.error(Rule::ReturnReportInProtectedFrame));
            }

            for operand in value.iter().chain(report) {
                validate_operand(unit, operand, block_id, None)?;
            }
        }
        MirTerminatorKind::Unreachable => {}
        MirTerminatorKind::Suspend {
            kind,
            payload,
            resume_state,
            resume,
            cancellation,
            registration,
            wake,
            ..
        } => {
            match (kind, payload) {
                (crate::MirSuspensionKind::TaskEvent, Some(payload)) => {
                    validate_operand(unit, payload, block_id, None)?;
                }
                (crate::MirSuspensionKind::Awaited | crate::MirSuspensionKind::Yield, None) => {}
                (crate::MirSuspensionKind::TaskEvent, None) => return Err(site.error(Rule::SuspensionPayloadMissing)),
                (crate::MirSuspensionKind::Awaited | crate::MirSuspensionKind::Yield, Some(_)) => {
                    return Err(site.error(Rule::SuspensionPayloadUnexpected));
                }
            };

            validate_frame_state(unit, *resume_state, site)?;
            validate_local_edge(unit, block_id, block.kind(), resume)?;

            let expected = unit
                .frame_descriptor()
                .expect("frame state validation requires a frame descriptor")
                .states()
                .iter()
                .find(|state| state.state() == *resume_state)
                .map(crate::MirFrameState::entry);

            if expected != Some(resume.target()) {
                return Err(site.error(Rule::SuspensionResumeTarget).about(resume.target()));
            }

            validate_cleanup_start(unit, block_id, cancellation)?;
            validate_runtime_role(unit, *registration, RuntimeAbiRole::SuspensionRegistration, site)?;
            validate_runtime_role(unit, *wake, RuntimeAbiRole::Wake, site)?;
        }
        MirTerminatorKind::ForwardRunResult { result, edges } => {
            validate_operand(unit, result, block_id, None)?;

            validate_edge_to(unit, block_id, edges.completed(), |kind| kind == MirBlockKind::Ordinary)?;
            validate_cleanup_start(unit, block_id, edges.panicked())?;
            validate_cleanup_start(unit, block_id, edges.cancelled())?;
        }
        MirTerminatorKind::TakeCallReport { completed, report } => {
            if !block
                .operations()
                .last()
                .and_then(|operation| unit.operation(*operation))
                .is_some_and(|operation| {
                    matches!(
                        operation.kind(),
                        crate::MirOperationKind::Call(_)
                            | crate::MirOperationKind::Async(crate::MirAsyncOperation::CommitAwaitedCompletion { .. })
                    )
                })
            {
                return Err(site.error(Rule::CallReportWithoutCall));
            }

            validate_local_edge(unit, block_id, block.kind(), completed)?;
            validate_place(unit, report, block_id, None)?;
        }
        MirTerminatorKind::CheckCallOutcome {
            completed,
            panicked,
            cancelled,
            completed_report,
            returned_input,
        } => {
            validate_call_outcome_check(unit, block_id, block, completed, *returned_input)?;

            for failure in [panicked, cancelled] {
                validate_call_failure_edge(unit, block_id, block.kind(), failure)?;
            }

            if let Some(report) = completed_report {
                validate_place(unit, report, block_id, None)?;
            }
        }
        MirTerminatorKind::BeginCleanup(edge) => {
            // A finalizer may return a new owned error during outer resolution.
            // Its own child graph must broadcast before that graph starts waiting.
            validate_cleanup_start(unit, block_id, edge)?;
        }
        MirTerminatorKind::ContinueCleanup(edge) => {
            if block.kind() != MirBlockKind::CleanupBroadcast {
                return Err(site.error(Rule::ContinueCleanupOutsideBroadcast));
            }

            if edge.phase() != MirCleanupPhase::LifecycleResolution {
                return Err(site.error(Rule::ContinueCleanupPhase));
            }

            validate_cleanup_edge(unit, block_id, edge)?;
        }
        MirTerminatorKind::Panic { report, cleanup } => {
            validate_operand(unit, report, block_id, None)?;
            validate_cleanup_start(unit, block_id, cleanup)?;
        }
        MirTerminatorKind::PropagatePanic { report, runtime }
        | MirTerminatorKind::PropagateCancellation { report, runtime } => {
            validate_operand(unit, report, block_id, None)?;
            validate_runtime_role(unit, *runtime, RuntimeAbiRole::PanicPropagation, site)?;
        }
        MirTerminatorKind::CancelCurrentRun { cleanup } => {
            validate_cleanup_start(unit, block_id, cleanup)?;
        }
    }

    if block.kind() == MirBlockKind::CleanupBroadcast
        && !matches!(
            block.terminator().kind(),
            MirTerminatorKind::Goto(_)
                | MirTerminatorKind::Branch { .. }
                | MirTerminatorKind::PatternBranch { .. }
                | MirTerminatorKind::Switch { .. }
                | MirTerminatorKind::InlineAssembly(_)
                | MirTerminatorKind::ContinueCleanup(_)
                | MirTerminatorKind::CheckCallOutcome { .. }
                | MirTerminatorKind::TakeCallReport { .. }
                | MirTerminatorKind::Return { value: None, report: None }
                | MirTerminatorKind::Unreachable
                | MirTerminatorKind::PropagatePanic { .. }
                | MirTerminatorKind::PropagateCancellation { .. }
        )
    {
        return Err(site.error(Rule::CleanupBroadcastTerminator));
    }

    Ok(())
}

fn validate_inline_assembly(
    unit: &MirUnit,
    block_id: MirBlockId,
    assembly: &crate::MirInlineAssemblyTerminator,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Terminator(block_id);

    if validate_operand(unit, assembly.inputs(), block_id, None)? != assembly.inputs_type() {
        return Err(site.error(Rule::AssemblyInputsType));
    }

    let operands_of = |kind| assembly.contract().operands().filter(|operand| operand.kind() == kind).count();

    if operands_of(bray_bound_tree::InlineAssemblyOperandKind::Label) != assembly.alternates().len() {
        return Err(site.error(Rule::AssemblyLabelCount));
    }

    if operands_of(bray_bound_tree::InlineAssemblyOperandKind::Symbol) != assembly.symbols().len() {
        return Err(site.error(Rule::AssemblySymbolCount));
    }

    let mut successors = BTreeSet::from([assembly.normal()]);

    for alternate in assembly.alternates() {
        let block = find_block(unit, *alternate, site)?;

        if !successors.insert(*alternate) {
            return Err(site.error(Rule::AssemblyAlternateDuplicate).about(*alternate));
        }

        if block.kind() != MirBlockKind::Ordinary {
            return Err(site.error(Rule::AssemblyAlternateKind).about(*alternate));
        }

        if !block.parameters().is_empty() {
            return Err(site.error(Rule::AssemblyAlternateParameters).about(*alternate));
        }
    }

    let normal = find_block(unit, assembly.normal(), site)?;

    if normal.kind() != MirBlockKind::Ordinary {
        return Err(site.error(Rule::AssemblyNormalKind).about(assembly.normal()));
    }

    let [parameter] = normal.parameters() else {
        return Err(site.error(Rule::AssemblyNormalParameterCount).about(assembly.normal()));
    };

    if find_value(unit, *parameter, site)?.ty() != assembly.output_type() {
        return Err(site.error(Rule::AssemblyNormalParameterType).about(assembly.normal()));
    }

    Ok(())
}

fn validate_iteration_item(
    unit: &MirUnit,
    site: MirValidationSite,
    item: MirBlockId,
    element_type: bray_symbols::TypeId,
) -> Result<(), MirValidationError> {
    let block = find_block(unit, item, site)?;

    if block.kind() != MirBlockKind::Ordinary {
        return Err(site.error(Rule::RangeItemBlockKind).about(item));
    }

    let [parameter] = block.parameters() else {
        return Err(site.error(Rule::RangeItemParameterCount).about(item));
    };

    if find_value(unit, *parameter, site)?.ty() != element_type {
        return Err(site.error(Rule::RangeItemParameterType).about(item));
    }

    Ok(())
}

fn validate_call_failure_edge(
    unit: &MirUnit,
    source: MirBlockId,
    source_kind: MirBlockKind,
    edge: &crate::MirCallFailureEdge,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Terminator(source);

    let block = find_block(unit, edge.target(), site)?;

    if block.kind() != source_kind {
        return Err(site.error(Rule::CallFailureTargetKind).about(edge.target()));
    }

    if !block.parameters().is_empty() {
        return Err(site.error(Rule::CallFailureTargetParameters).about(edge.target()));
    }

    validate_place(unit, edge.report(), source, None)
}

fn validate_call_outcome_check(
    unit: &MirUnit,
    source: MirBlockId,
    block: &MirBlock,
    completed: &MirEdge,
    returned_input: Option<MirStorageId>,
) -> Result<(), MirValidationError> {
    validate_local_edge(unit, source, block.kind(), completed)?;

    let operation = block.operations().last().and_then(|operation| unit.operation(*operation));
    let returned = operation.and_then(|operation| operation.kind().returned_input());

    // A failure hands back a whole storage, so the operation must take its input from one.
    if returned_input != returned.map(crate::MirPlace::storage)
        || returned.is_some_and(|place| !place.projections().is_empty())
    {
        return Err(MirValidationSite::Terminator(source).error(Rule::CallFailureReturnedInput));
    }

    let propagates_panic = operation.is_some_and(|operation| match operation.kind() {
        kind if kind.input_preserved_on_rejection().is_some() => true,
        crate::MirOperationKind::Call(call) => call.may_propagate_panic(),
        crate::MirOperationKind::Construct(construction) => {
            matches!(construction.target(), crate::ConstructionTarget::TypeForm { .. })
        }
        crate::MirOperationKind::Memory(memory) => memory.kind().requires_checked_outcome(),
        crate::MirOperationKind::Text(text) => text.kind() == crate::MirTextOperationKind::Release,
        crate::MirOperationKind::Async(
            crate::MirAsyncOperation::CommitAwaitedCompletion { .. }
            | crate::MirAsyncOperation::BroadcastInactiveFrame { .. }
            | crate::MirAsyncOperation::ResolveInactiveFrame { .. }
            | crate::MirAsyncOperation::QuiesceInactiveFrame { .. }
            | crate::MirAsyncOperation::DestroyInactiveFrame { .. },
        )
        | crate::MirOperationKind::AdmitOutgoing { .. }
        | crate::MirOperationKind::Cleanup { .. }
        | crate::MirOperationKind::Quiesce { .. }
        | crate::MirOperationKind::ReleaseBuffer { .. }
        | crate::MirOperationKind::ReleaseOwnedStorage { .. }
        | crate::MirOperationKind::Destroy { .. } => true,
        _ => false,
    });

    if !propagates_panic {
        return Err(MirValidationSite::Terminator(source).error(Rule::CallOutcomeWithoutFallibleOperation));
    }

    Ok(())
}

/// Validates an edge that stays within its source block kind.
fn validate_local_edge(
    unit: &MirUnit,
    source: MirBlockId,
    source_kind: MirBlockKind,
    edge: &MirEdge,
) -> Result<(), MirValidationError> {
    validate_edge_to(unit, source, edge, |kind| kind == source_kind)
}

/// Validates a jump, which may also leave lifecycle resolution for ordinary code.
fn validate_goto_edge(
    unit: &MirUnit,
    source: MirBlockId,
    source_kind: MirBlockKind,
    edge: &MirEdge,
) -> Result<(), MirValidationError> {
    validate_edge_to(unit, source, edge, |kind| {
        kind == source_kind || (source_kind == MirBlockKind::LifecycleResolution && kind == MirBlockKind::Ordinary)
    })
}

fn validate_cleanup_start(
    unit: &MirUnit,
    block: MirBlockId,
    cleanup: &MirCleanupEdge,
) -> Result<(), MirValidationError> {
    if cleanup.phase() != MirCleanupPhase::TaskCancellation {
        return Err(MirValidationSite::Terminator(block).error(Rule::CleanupStartPhase));
    }

    validate_cleanup_edge(unit, block, cleanup)
}

fn validate_cleanup_edge(
    unit: &MirUnit,
    source: MirBlockId,
    cleanup: &MirCleanupEdge,
) -> Result<(), MirValidationError> {
    let expected = match cleanup.phase() {
        MirCleanupPhase::TaskCancellation => MirBlockKind::CleanupBroadcast,
        MirCleanupPhase::LifecycleResolution => MirBlockKind::LifecycleResolution,
    };

    validate_edge_to(unit, source, cleanup.edge(), |kind| kind == expected)
}

/// Validates an edge whose target block kind satisfies `allows_target`.
fn validate_edge_to(
    unit: &MirUnit,
    source: MirBlockId,
    edge: &MirEdge,
    allows_target: impl FnOnce(MirBlockKind) -> bool,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Terminator(source);

    let target = find_block(unit, edge.target(), site)?;

    if edge.arguments().len() != target.parameters().len() {
        return Err(site.error(Rule::EdgeArgumentCount).about(edge.target()));
    }

    for (argument, parameter) in edge.arguments().iter().zip(target.parameters()) {
        if validate_operand(unit, argument, source, None)? != find_value(unit, *parameter, site)?.ty() {
            return Err(site.error(Rule::EdgeArgumentType).about(edge.target()));
        }
    }

    if !allows_target(target.kind()) {
        return Err(site.error(Rule::EdgeBlockKind).about(edge.target()));
    }

    Ok(())
}
