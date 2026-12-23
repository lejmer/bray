use std::collections::{BTreeMap, BTreeSet};

use bray_diagnostics::DiagnosticOwnedInputChange;
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirOperand, MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId,
    MirStorageKind, MirTaskTerminalState, MirTerminatorKind, MirUnit,
};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};

use super::dataflow::BodyLocation;
use super::facts::{BodyFacts, block_index};
use super::loans::is_behind_reference;

/// The result that a body hands over where it completes normally. A body without a result value has none.
pub(super) struct Completion<'unit> {
    pub(super) result: Option<&'unit MirOperand>,
}

/// Returns how a body completes normally at a location, when it does. An asynchronous body publishes its result and then
/// returns nothing.
pub(super) fn completion_at(unit: &MirUnit, location: BodyLocation) -> Option<Completion<'_>> {
    match location {
        BodyLocation::Operation(id) => {
            let operation = unit.operation(id).expect("a block lists operations of its body");

            match operation.kind() {
                MirOperationKind::Async(MirAsyncOperation::PublishTerminalState {
                    state: MirTaskTerminalState::Completed(value),
                    ..
                }) => Some(Completion { result: Some(value) }),
                _ => None,
            }
        }
        BodyLocation::Terminator(block) => {
            let terminator = unit.block(block).expect("a location lies in its body").terminator();

            match terminator.kind() {
                MirTerminatorKind::Return { value, .. } if unit.kind().protected_frame().is_none() => {
                    Some(Completion { result: value.as_ref() })
                }
                _ => None,
            }
        }
    }
}

/// Returns how a body changes the inputs that it owns on a path to a normal completion, by their positions. What ends an
/// input at the end of the body doesn't count, and neither do paths through `unreached` blocks.
pub fn changed_inputs(
    unit: &MirUnit,
    facts: &BodyFacts,
    constants: &SemanticValueStore,
    unreached: &BTreeSet<MirBlockId>,
) -> BTreeMap<u32, DiagnosticOwnedInputChange> {
    let mut owned = BTreeMap::new();

    for (storage, data) in unit.storages_with_ids() {
        let holds_borrow = matches!(constants.type_data(data.ty()), TypeData::Borrow { .. });

        // A destructor's receiver stays in the storage of its owner, but the body may change it like one of its own.
        let position = match data.kind() {
            MirStorageKind::Parameter(position) => Some(position),
            MirStorageKind::BorrowedParameter(position) if !holds_borrow => Some(position),
            _ => None,
        };

        if let Some(position) = position {
            owned.insert(storage, (*position, holds_borrow));
        }
    }

    let mut changes = BTreeMap::new();

    if owned.is_empty() {
        return changes;
    }

    let mut add = |storage: MirStorageId, projections: &[MirProjection], effect| {
        // What an input leads to is in other storage.
        // A parameter that holds a borrow changes only when the body replaces the borrow. Moving the borrow on leaves the
        // value that the caller lent.
        if let Some((position, holds_borrow)) = owned.get(&storage)
            && let Some(change) = change(effect)
            && !(*holds_borrow && change == DiagnosticOwnedInputChange::Moved)
            && !is_behind_reference(projections)
        {
            let current = changes.entry(*position).or_insert(change);

            *current = change.max(*current);
        }
    };

    for block in completing_blocks(unit, facts, unreached) {
        let data = unit.block(block).expect("an ordered block belongs to its body");

        for id in data.operations() {
            let operation = unit.operation(*id).expect("a block lists operations of its body").kind();

            if !matches!(operation, MirOperationKind::Cleanup { .. }) {
                operation.for_each_place_effect(&mut add);
            }
        }

        let terminator = data.terminator().kind();

        terminator.for_each_place_effect(&mut add);
        terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut add));
    }

    changes
}

/// Returns the blocks from which the body can complete normally on a path without `unreached` blocks.
fn completing_blocks(unit: &MirUnit, facts: &BodyFacts, unreached: &BTreeSet<MirBlockId>) -> Vec<MirBlockId> {
    let completes = |block: &MirBlockId| {
        unit.block(*block)
            .expect("an ordered block belongs to its body")
            .operations()
            .iter()
            .map(|operation| BodyLocation::Operation(*operation))
            .chain([BodyLocation::Terminator(*block)])
            .any(|location| completion_at(unit, location).is_some())
    };

    let mut completing = facts
        .order()
        .iter()
        .copied()
        .filter(|block| !unreached.contains(block) && completes(block))
        .collect::<Vec<_>>();

    let mut found = vec![false; unit.blocks().len()];

    for block in completing.iter().chain(unreached) {
        found[block_index(*block)] = true;
    }

    let mut next = 0;

    while let Some(block) = completing.get(next).copied() {
        next += 1;

        for from in facts.predecessors(block) {
            if !std::mem::replace(&mut found[block_index(*from)], true) {
                completing.push(*from);
            }
        }
    }

    completing
}

const fn change(effect: MirPlaceEffect) -> Option<DiagnosticOwnedInputChange> {
    match effect {
        MirPlaceEffect::Move => Some(DiagnosticOwnedInputChange::Moved),
        MirPlaceEffect::Initialize
        | MirPlaceEffect::Assign
        | MirPlaceEffect::Update
        | MirPlaceEffect::Borrow(BorrowKind::Mutable) => Some(DiagnosticOwnedInputChange::Changed),
        MirPlaceEffect::Read
        | MirPlaceEffect::Measure
        | MirPlaceEffect::Borrow(BorrowKind::Shared)
        | MirPlaceEffect::End => None,
    }
}
