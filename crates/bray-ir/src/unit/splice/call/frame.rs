//! Runs the body of an awaited function inside the frame that awaits it.

use std::collections::{BTreeMap, BTreeSet};

use bray_mir_construction::MirConstructionCapability;
use bray_symbols::TypeId;

use super::entry::{MirInlineParameters, Spliced, splice_call};
use crate::unit::direct_completion::{
    complete_awaited_call, find_awaited_calls, renumber_frame_states, return_publications, with_entries,
};
use crate::unit::local_id_remap::MirLocalIdMapping;
use crate::unit::reconstruction::{reconstruct_reachable, reconstruct_without_entries};
use crate::{
    MirAsyncOperation, MirBlockId, MirCallableReference, MirCapacityError, MirFrameState, MirFrameStateId,
    MirOperationId, MirOperationKind, MirRuntimeReference, MirStorageKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
    MirUnitKind,
};

/// Replaces an await with the body of the async function that it calls. The states where that body waits become states
/// of the awaiting frame.
///
/// `creation` creates the awaited future, as [`awaited_calls`](crate::awaited_calls) returns it. The types are the
/// concrete ones of both bodies. Returns `None` when the bodies can't share a frame.
#[expect(clippy::too_many_arguments, reason = "a merge joins both bodies with their concrete types and callables")]
pub fn merge_awaited_call(
    capability: MirConstructionCapability,
    caller: &MirUnit,
    creation: MirOperationId,
    callee: &MirUnit,
    concrete_types: &BTreeMap<TypeId, TypeId>,
    caller_types: &BTreeMap<TypeId, TypeId>,
    callables: &BTreeMap<MirCallableReference, MirCallableReference>,
    propagation: MirRuntimeReference,
) -> Result<Option<MirUnit>, MirCapacityError> {
    let (Some(awaited), MirUnitKind::ProtectedAsyncFrame(frame)) = (
        find_awaited_calls(caller).find(|awaited| awaited.creation == creation),
        caller.kind(),
    ) else {
        return Ok(None);
    };

    let Some(body) = started_body(capability, callee)? else {
        return Ok(None);
    };

    let descriptor = caller.frame_descriptor().expect("only a protected frame awaits");

    let waiting = descriptor
        .states()
        .iter()
        .find(|state| state.state() == awaited.state)
        .expect("an await resumes a state of its frame")
        .retention();

    let caller_broadcasts = !broadcasts_nothing(caller, waiting.broadcast());

    // Both frames would cancel tasks here, the awaiting one first.
    if caller_broadcasts && can_broadcast(&body) {
        return Ok(None);
    }

    let (mut descriptor, renumbered) = descriptor.without_states(&BTreeSet::from([awaited.state]));

    let mut builder = MirUnitBuilder::for_expansion(capability, caller);

    complete_awaited_call(&mut builder, caller, &awaited);
    renumber_frame_states(&mut builder, caller, &renumbered);

    let called = builder.finish(caller.entry());

    let site = *called
        .block(awaited.block)
        .expect("an expansion keeps its blocks")
        .operations()
        .last()
        .expect("the call replaces the await");

    let own_states = waiting_states(&body)
        .zip(descriptor.states().len()..)
        .map(|(state, ordinal)| {
            let ordinal = crate::id::compact_slot(ordinal).ok_or(MirCapacityError::IdentityCapacityExceeded)?;

            Ok((state.state(), MirFrameStateId::new(ordinal)))
        })
        .collect::<Result<BTreeMap<_, _>, MirCapacityError>>()?;

    let mut builder = MirUnitBuilder::for_expansion(capability, &body);

    return_publications(&mut builder, &body, propagation);
    renumber_frame_states(&mut builder, &body, &own_states);

    for operation in &mut builder.operations {
        if let MirOperationKind::Async(
            MirAsyncOperation::ResumeFrame { frame: current, .. }
            | MirAsyncOperation::ComposeAwaitedFrame { parent: current, .. },
        ) = &mut operation.kind
        {
            *current = *frame;
        }
    }

    builder.set_frame_descriptor(body.frame_descriptor().expect("a started body keeps its states").clone());

    let returning = builder.finish(body.entry());
    let unchanged = BTreeMap::new();

    let Some(Spliced { mut builder, caller_ids, callee_ids }) = splice_call(
        &called,
        site,
        &returning,
        concrete_types,
        caller_types,
        &unchanged,
        MirInlineParameters::Stored { callables },
    )?
    else {
        return Ok(None);
    };

    descriptor.remap_local_ids(&caller_ids);

    let added = waiting_states(&body).map(|state| {
        let broadcast = if caller_broadcasts {
            caller_ids.block(waiting.broadcast())
        } else {
            callee_ids.block(state.retention().broadcast())
        };

        let retention = waiting
            .clone()
            .with_requirements_of(state.retention())
            .with_broadcast(broadcast);

        MirFrameState::new(own_states[&state.state()], callee_ids.block(state.entry()), retention)
    });

    builder.set_frame_descriptor(descriptor.with_states(descriptor.states().iter().cloned().chain(added)));

    let merged = builder.finish(caller_ids.block(caller.entry()));

    reconstruct_reachable(capability, &merged).map(|(unit, _)| Some(unit))
}

/// Returns a frame body without the entries that end a frame that never ran or a result that nobody takes. An awaiting
/// frame needs neither.
fn started_body(capability: MirConstructionCapability, unit: &MirUnit) -> Result<Option<MirUnit>, MirCapacityError> {
    let Some(descriptor) = unit.frame_descriptor() else {
        return Ok(None);
    };

    let own_storage = |kind: &MirStorageKind| {
        !matches!(
            kind,
            MirStorageKind::BorrowedParameter(_)
                | MirStorageKind::CurrentFrame
                | MirStorageKind::CurrentTask
                | MirStorageKind::ChildTask
        )
    };

    let fits = unit.storages().iter().all(|storage| own_storage(storage.kind()))
        && unit.blocks().iter().all(|block| {
            !matches!(
                block.terminator().kind(),
                MirTerminatorKind::PropagatePanic { .. } | MirTerminatorKind::PropagateCancellation { .. }
            )
        });

    if !fits {
        return Ok(None);
    }

    let states = descriptor.states().iter().filter(|state| {
        !state.retention().is_completion_cleanup()
            && Some(state.state()) != descriptor.completion_state()
            && Some(state.state()) != descriptor.synchronous_disposal()
    });

    let entered = with_entries(unit, descriptor.with_states(states.cloned()));

    reconstruct_without_entries(capability, &entered, &BTreeMap::new(), &BTreeSet::new()).map(Some)
}

/// Returns the states where a started body waits. It enters the first state at once.
fn waiting_states(body: &MirUnit) -> impl Iterator<Item = &MirFrameState> {
    let descriptor = body.frame_descriptor().expect("a started body keeps its states");

    descriptor.states().iter().skip(1)
}

/// Whether a body can own tasks that a cancellation has to reach while it waits.
fn can_broadcast(body: &MirUnit) -> bool {
    let cleanups = body
        .operations()
        .iter()
        .filter_map(|operation| operation.kind().cleanup_collection()?.retention())
        .map(|retention| retention.broadcast());

    waiting_states(body)
        .map(|state| state.retention().broadcast())
        .chain(cleanups)
        .any(|broadcast| !broadcasts_nothing(body, broadcast))
}

/// Whether a broadcast entry only returns.
fn broadcasts_nothing(unit: &MirUnit, mut entry: MirBlockId) -> bool {
    let mut visited = BTreeSet::new();

    while visited.insert(entry) {
        let block = unit.block(entry).expect("a broadcast entry belongs to its unit");

        match block.terminator().kind() {
            _ if !block.operations().is_empty() => return false,
            MirTerminatorKind::Goto(edge) => entry = edge.target(),
            MirTerminatorKind::Return { value: None } => return true,
            _ => return false,
        }
    }

    false
}
