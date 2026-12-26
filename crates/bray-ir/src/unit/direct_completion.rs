//! Turns awaits of functions that never suspend into ordinary calls, and the bodies of such functions into ordinary ones.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_mir_construction::MirConstructionCapability;

use super::reconstruction::{reconstruct_reachable, reconstruct_without_entries};
use crate::{
    MirAsyncOperation, MirBlock, MirBlockId, MirCall, MirCapacityError, MirFrameComposition, MirFrameDescriptor,
    MirFrameInitializer, MirFrameStateId, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirOutgoingOwner,
    MirRuntimeReference, MirStorageKind, MirStoreKind, MirSuspensionKind, MirTaskTerminalState, MirTerminator,
    MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind, MirValue, MirValueId, MirValueOrigin,
};

/// An await of a direct call whose future exists only for the await.
pub(super) struct AwaitedCall<'unit> {
    /// The block that creates the future and suspends.
    pub(super) block: MirBlockId,
    /// The operation that creates the future.
    pub(super) creation: MirOperationId,
    call: &'unit MirCall,
    /// The block that admits the cleanup of the future.
    admission: Option<MirBlockId>,
    /// How many of the last operations of the block belong to the await.
    length: usize,
    /// The frame state that the await resumes.
    pub(super) state: MirFrameStateId,
    /// The value that the await produces.
    completion: MirValueId,
    /// How the body continues with the outcome.
    outcome: &'unit MirTerminator,
}

/// Returns the calls that a protected frame awaits where it creates their futures, with the operation that creates each
/// future.
pub fn awaited_calls(unit: &MirUnit) -> impl Iterator<Item = (MirOperationId, &MirCall)> {
    find_awaited_calls(unit).map(|awaited| (awaited.creation, awaited.call))
}

/// Whether a protected frame can suspend only in the calls that [`awaited_calls`] returns.
///
/// A caller that doesn't suspend never delivers cancellation to the frame, so its cancellation entries don't count.
pub fn suspends_only_in_awaited_calls(unit: &MirUnit) -> bool {
    let awaited = find_awaited_calls(unit).map(|awaited| awaited.block).collect::<BTreeSet<_>>();
    let mut visited = BTreeSet::new();
    let mut pending = vec![unit.entry()];

    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }

        let block = unit.block(id).expect("a successor belongs to its unit");

        if let Some(undelivered) = undelivered_edge(unit, block) {
            pending.push(undelivered.target());

            continue;
        }

        if block.operations().iter().any(|operation| observes_delivery(unit, *operation)) {
            return false;
        }

        match block.terminator().kind() {
            MirTerminatorKind::Suspend { resume, .. } if awaited.contains(&id) => pending.push(resume.target()),
            MirTerminatorKind::Suspend { .. } => return false,
            terminator => terminator.for_each_successor(|successor| pending.push(successor)),
        }
    }

    true
}

/// Replaces the awaits of the futures that `creations` create with ordinary calls. The functions must never suspend.
///
/// # Errors
///
/// Returns an error when the rebuilt body does not fit its identity spaces.
pub fn complete_awaited_calls(
    capability: MirConstructionCapability,
    unit: &MirUnit,
    creations: &BTreeSet<MirOperationId>,
) -> Result<MirUnit, MirCapacityError> {
    let mut builder = MirUnitBuilder::for_expansion(capability, unit);
    let mut states = BTreeSet::new();

    for awaited in find_awaited_calls(unit).filter(|awaited| creations.contains(&awaited.creation)) {
        states.insert(awaited.state);
        complete_awaited_call(&mut builder, unit, &awaited);
    }

    let descriptor = unit.frame_descriptor().expect("only a protected frame awaits");

    let (descriptor, renumbered) = descriptor.without_states(&states);

    renumber_frame_states(&mut builder, unit, &renumbered);
    builder.set_frame_descriptor(descriptor);

    let completed = builder.finish(unit.entry());

    reconstruct_reachable(capability, &completed).map(|(unit, _)| unit)
}

/// Returns the body of a protected frame that never suspends as the body of an ordinary function. It returns what the
/// frame publishes.
///
/// # Errors
///
/// Returns an error when the rebuilt body does not fit its identity spaces.
pub fn directly_completing_body(
    capability: MirConstructionCapability,
    unit: &MirUnit,
    propagation: MirRuntimeReference,
) -> Result<MirUnit, MirCapacityError> {
    let entered = without_delivered_cancellation(capability, unit)?;
    let mut builder = MirUnitBuilder::for_expansion(capability, &entered);

    builder.kind = MirUnitKind::Synchronous;

    return_publications(&mut builder, &entered, propagation);

    let body = builder.finish(entered.entry());

    reconstruct_reachable(capability, &body).map(|(unit, _)| unit)
}

/// Lets a body end with what it would publish, as an ordinary function ends.
pub(super) fn return_publications(builder: &mut MirUnitBuilder, unit: &MirUnit, propagation: MirRuntimeReference) {
    for (id, block) in unit.blocks_with_ids() {
        let publishes = block.operations().last().is_some_and(|operation| {
            matches!(
                unit.operation(*operation).expect("a block lists its operations").kind(),
                MirOperationKind::Async(MirAsyncOperation::PublishTerminalState { .. })
            )
        });

        if !publishes {
            continue;
        }

        let (publication, terminator) = builder.take_last_effect(id);

        let MirOperationKind::Async(MirAsyncOperation::PublishTerminalState { state, .. }) = publication.kind() else {
            panic!("the last operation publishes the outcome: {publication:?}");
        };

        let kind = match state {
            MirTaskTerminalState::Completed(value) => MirTerminatorKind::Return { value: Some(value.clone()) },
            MirTaskTerminalState::Panicked(report) => {
                MirTerminatorKind::PropagatePanic { report: report.clone(), runtime: propagation }
            }
            MirTaskTerminalState::Cancelled(report) => {
                MirTerminatorKind::PropagateCancellation { report: report.clone(), runtime: propagation }
            }
        };

        builder.set_terminator(id, terminator.source().clone(), kind);
    }
}

/// Removes every frame entry but the first, and the ways that only delivered cancellation takes.
fn without_delivered_cancellation(
    capability: MirConstructionCapability,
    unit: &MirUnit,
) -> Result<MirUnit, MirCapacityError> {
    let descriptor = unit.frame_descriptor().expect("only a protected frame completes directly");

    let mut entered = with_entries(unit, descriptor.with_states([descriptor.states()[0].clone()]));

    // A cleanup keeps the states of a frame only for a step that suspends.
    for operation in Arc::make_mut(&mut entered.operations) {
        if let Some(Some(collection)) = operation.kind.cleanup_collection_slot() {
            collection.retention = None;
        }
    }

    let undelivered = unit
        .blocks_with_ids()
        .filter_map(|(id, block)| Some((id, MirTerminatorKind::Goto(undelivered_edge(unit, block)?.clone()))))
        .collect::<BTreeMap<_, _>>();

    let observations = unit
        .operations_with_ids()
        .filter(|(id, _)| observes_delivery(unit, *id))
        .map(|(id, _)| id)
        .collect();

    reconstruct_without_entries(capability, &entered, &undelivered, &observations)
}

/// Returns a frame body with the entries of `descriptor`, which doesn't have the one that ends an untaken result.
pub(super) fn with_entries(unit: &MirUnit, descriptor: MirFrameDescriptor) -> MirUnit {
    // Node tables stay shared with the frame until reconstruction removes the other entries.
    let mut entered = unit.clone();

    entered.frame_descriptor = Some(descriptor);

    // Only the entry that ends an untaken result reads its slot.
    for storage in Arc::make_mut(&mut entered.storages) {
        if matches!(storage.kind(), MirStorageKind::FrameCompletion) {
            storage.become_temporary();
        }
    }

    entered
}

/// Puts an ordinary call where a block creates a future and awaits it.
pub(super) fn complete_awaited_call(builder: &mut MirUnitBuilder, unit: &MirUnit, awaited: &AwaitedCall<'_>) {
    if let Some(admission) = awaited.admission {
        let (_, terminator) = builder.take_last_effect(admission);

        let MirTerminatorKind::CheckCallOutcome { completed, .. } = terminator.kind() else {
            panic!("an admission ends at its outcome: {terminator:?}");
        };

        builder.set_terminator(
            admission,
            terminator.source().clone(),
            MirTerminatorKind::Goto(completed.clone()),
        );
    }

    let slot = |id: MirOperationId| id.to_index().expect("an operation has a local slot");
    let created = unit.operation(awaited.creation).expect("the future has its creation");
    let result = created.result().expect("a creation produces its future");
    let ty = unit.value(awaited.completion).expect("the await produces a value").ty();

    // The value that was the future becomes the completion.
    let value = &mut builder.values[result.to_index().expect("a value has a local slot")];

    *value = MirValue::new(value.source().clone(), ty, MirValueOrigin::Operation(awaited.creation));

    builder.operations[slot(awaited.creation)] = MirOperation::new(
        created.source().clone(),
        MirOperationKind::Call(Box::new(awaited.call.clone().completing_directly(ty))),
        Some(result),
    );

    let mut operations = builder.block_operations(awaited.block).to_vec();
    let rest = operations.split_off(operations.len() - awaited.length);

    for removed in rest.into_iter().filter(|operation| *operation != awaited.creation) {
        builder.remove_operation(removed);
    }

    operations.push(awaited.creation);
    builder.set_block_operations(awaited.block, operations);

    let mut outcome = awaited.outcome.kind().clone();

    outcome.substitute_values(&BTreeMap::from([(awaited.completion, MirOperand::Value(result))]));

    builder.take_terminator(awaited.block);
    builder.set_terminator(awaited.block, awaited.outcome.source().clone(), outcome);
}

/// Gives the frame states that the body names their new identities.
pub(super) fn renumber_frame_states(
    builder: &mut MirUnitBuilder,
    unit: &MirUnit,
    states: &BTreeMap<MirFrameStateId, MirFrameStateId>,
) {
    for operation in &mut builder.operations {
        if let MirOperationKind::Async(
            MirAsyncOperation::ResumeFrame { state, .. }
            | MirAsyncOperation::ComposeAwaitedFrame { resume_state: state, .. },
        ) = &mut operation.kind
            && let Some(renumbered) = states.get(state)
        {
            *state = *renumbered;
        }
    }

    for (id, block) in unit.blocks_with_ids() {
        if let MirTerminatorKind::Suspend { resume_state, .. } = block.terminator().kind()
            && let Some(renumbered) = states.get(resume_state)
        {
            let mut suspension = builder.take_terminator(id);

            if let MirTerminatorKind::Suspend { resume_state, .. } = &mut suspension.kind {
                *resume_state = *renumbered;
            }

            builder.set_terminator(id, suspension.source().clone(), suspension.kind().clone());
        }
    }
}

pub(super) fn find_awaited_calls(unit: &MirUnit) -> impl Iterator<Item = AwaitedCall<'_>> {
    let mut predecessors = BTreeMap::<_, Vec<_>>::new();

    for (id, block) in unit.blocks_with_ids() {
        block
            .terminator()
            .kind()
            .for_each_successor(|successor| predecessors.entry(successor).or_default().push(id));
    }

    unit.blocks_with_ids()
        .filter_map(move |(id, block)| awaited_call(unit, id, block, predecessors.get(&id).map_or(&[], Vec::as_slice)))
}

fn awaited_call<'unit>(
    unit: &'unit MirUnit,
    id: MirBlockId,
    block: &'unit MirBlock,
    predecessors: &[MirBlockId],
) -> Option<AwaitedCall<'unit>> {
    let MirTerminatorKind::Suspend {
        kind: MirSuspensionKind::Awaited,
        resume_state,
        resume,
        ..
    } = block.terminator().kind()
    else {
        return None;
    };

    let mut operations = block
        .operations()
        .iter()
        .rev()
        .map(|id| (*id, unit.operation(*id).expect("a block lists its operations")));

    let MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame {
        frame,
        composition: MirFrameComposition::Completion(_),
        ..
    }) = operations.next()?.1.kind()
    else {
        return None;
    };

    let (mut length, mut next) = (2, operations.next()?);

    let future = match frame {
        MirOperand::Value(future) => *future,
        MirOperand::Move(slot) => match next.1.kind() {
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination,
                value: MirOperand::Value(future),
            } if destination == slot && slot.projections().is_empty() => {
                length += 1;
                next = operations.next()?;

                *future
            }
            _ => return None,
        },
        _ => return None,
    };

    let mut discharged = None;

    if let MirOperationKind::DischargeOutgoing { owner, .. } = next.1.kind() {
        discharged = Some(owner);
        length += 1;
        next = operations.next()?;
    }

    let MirOperationKind::Async(MirAsyncOperation::CreateFrame {
        initializer: MirFrameInitializer::Callable(call),
        ..
    }) = next.1.kind()
    else {
        return None;
    };

    // Only a selected function has a body that can complete directly.
    if next.1.result() != Some(future) || call.callable_selection().is_none() || call.takes_present_completion() {
        return None;
    }

    let admission = match discharged {
        Some(owner) => Some(admitting_block(unit, owner, predecessors)?),
        None => None,
    };

    let resumed = unit.block(resume.target()).expect("a successor belongs to its unit");

    let [commit] = resumed.operations() else {
        return None;
    };

    let commit = unit.operation(*commit).expect("a block lists its operations");

    let (
        MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion { .. }),
        MirTerminatorKind::CheckCallOutcome { .. },
    ) = (commit.kind(), resumed.terminator().kind())
    else {
        return None;
    };

    Some(AwaitedCall {
        block: id,
        creation: next.0,
        call,
        admission,
        length,
        state: *resume_state,
        completion: commit.result()?,
        outcome: resumed.terminator(),
    })
}

/// Returns the only block that leads to a creation, when it ends with the admission of what the creation discharges.
fn admitting_block(unit: &MirUnit, discharged: &MirOutgoingOwner, predecessors: &[MirBlockId]) -> Option<MirBlockId> {
    let [predecessor] = predecessors else {
        return None;
    };

    let block = unit.block(*predecessor).expect("a predecessor belongs to its unit");

    let last = unit
        .operation(*block.operations().last()?)
        .expect("a block lists its operations");

    matches!(last.kind(), MirOperationKind::AdmitOutgoing { owner, .. } if owner == discharged).then_some(*predecessor)
}

/// Returns where a block that only asks for delivered cancellation continues without it.
fn undelivered_edge<'unit>(unit: &MirUnit, block: &'unit MirBlock) -> Option<&'unit crate::MirEdge> {
    let MirTerminatorKind::Branch {
        condition: MirOperand::Value(condition), else_edge, ..
    } = block.terminator().kind()
    else {
        return None;
    };

    let MirValueOrigin::Operation(origin) = unit.value(*condition)?.origin() else {
        return None;
    };

    observes_delivery(unit, origin).then_some(else_edge)
}

fn observes_delivery(unit: &MirUnit, operation: MirOperationId) -> bool {
    matches!(
        unit.operation(operation).expect("an observed value has its producer").kind(),
        MirOperationKind::Async(MirAsyncOperation::ObserveFrameCancellation)
    )
}
