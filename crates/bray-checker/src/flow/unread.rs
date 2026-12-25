//! Stores whose value a body never reads.

use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::BoundNodeOrigin;
use bray_ir::{
    MirOperation, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirSourceAnchor, MirStorageId,
    MirStorageKind, MirSuccessor, MirTerminatorKind, MirUnit,
};
use bray_symbols::TypeId;

use super::dataflow::{BackwardAnalysis, BodyLocation, body_operation, solve_backward};
use super::dense::{DenseIndex, DenseSet};
use super::facts::BodyFacts;
use super::loans::is_behind_reference;

/// A store into a variable whose value is replaced or dropped before anything reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnreadStore {
    /// The source that stores the value.
    pub origin: BoundNodeOrigin,
    /// The source that declares the variable. A value without a name can have a storage as well.
    pub variable: BoundNodeOrigin,
    /// Whether the variable is a parameter.
    pub is_parameter: bool,
    /// The type of the variable that gets the value.
    pub ty: TypeId,
}

/// Finds the stores into local variables and parameters whose value nothing reads.
///
/// A borrow can read a value at any later time, so a borrowed variable has no such store. A variable that nothing
/// reads at all has none either, because the whole variable is unread then.
pub fn unread_stores(unit: &MirUnit) -> Vec<UnreadStore> {
    let candidates = repeatedly_written(unit);

    if candidates.is_empty() {
        return Vec::new();
    }

    let facts = BodyFacts::new(unit);
    let analysis = ReadAnalysis { unit };
    let results = solve_backward(unit, &facts, &analysis);

    // Lowering can write one store of the source into several blocks. The value is unread when none of them needs it.
    let mut stores = BTreeMap::new();

    for block in facts.order() {
        let mut after = None;

        results.replay(&analysis, unit, &facts, *block, |location, state| {
            if let BodyLocation::Operation(id) = location
                && let operation = body_operation(unit, id)
                && let MirOperationKind::Store { destination, .. } = operation.kind()
                && let MirSourceAnchor::Source(origin) = operation.source()
                && !is_behind_reference(destination.projections())
                && let slot = Slot(destination.storage().slot())
                && candidates.contains(&slot)
            {
                let after: &DenseSet<Slot> = after.as_ref().expect("a terminator follows every operation");
                let is_read = after.contains(slot);

                *stores.entry((*origin, destination.storage())).or_insert(false) |= is_read;
            }

            after = Some(state.clone());
        });
    }

    stores
        .into_iter()
        .filter(|(_, is_read)| !is_read)
        .filter_map(|((origin, storage), _)| {
            let storage = unit.storage(storage).expect("a store names a storage of its body");

            let MirSourceAnchor::Source(variable) = storage.source() else {
                return None;
            };

            Some(UnreadStore {
                origin,
                variable: *variable,
                is_parameter: matches!(storage.kind(), MirStorageKind::Parameter(_)),
                ty: storage.ty(),
            })
        })
        .collect()
}

/// Returns the variables that a body reads and writes more than once, without ever borrowing them.
fn repeatedly_written(unit: &MirUnit) -> BTreeSet<Slot> {
    let mut uses = vec![VariableUses::default(); unit.storages().len()];

    let mut visit = |storage: MirStorageId, projections: &[MirProjection], effect| {
        let uses = &mut uses[Slot(storage.slot()).index()];

        match effect {
            MirPlaceEffect::Borrow(_) => uses.is_borrowed = true,
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign if !is_behind_reference(projections) => {
                uses.writes += 1
            }
            MirPlaceEffect::End => {}
            _ => uses.is_read = true,
        }
    };

    for operation in unit.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in unit.blocks() {
        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(&mut visit);
        terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }

    unit.storages()
        .iter()
        .zip(uses)
        .enumerate()
        .filter(|(_, (storage, uses))| {
            let is_variable = matches!(storage.kind(), MirStorageKind::Local | MirStorageKind::Parameter(_));

            is_variable && uses.is_read && uses.writes > 1 && !uses.is_borrowed
        })
        .map(|(index, _)| Slot::from_index(index))
        .collect()
}

/// What a body does with one variable.
#[derive(Clone, Copy, Default)]
struct VariableUses {
    is_read: bool,
    is_borrowed: bool,
    writes: usize,
}

/// A storage of one body.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Slot(u32);

impl DenseIndex for Slot {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("slots fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX slots"))
    }
}

/// Finds which storages a body may still read.
struct ReadAnalysis<'body> {
    unit: &'body MirUnit,
}

impl ReadAnalysis<'_> {
    /// Applies effects in reverse evaluation order, so each one sees the state after it.
    fn apply_effects(
        state: &mut DenseSet<Slot>,
        visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        let mut effects = Vec::new();

        visit(&mut |storage, projections, effect| {
            effects.push((
                Slot(storage.slot()),
                projections.is_empty(),
                is_behind_reference(projections),
                effect,
            ));
        });

        for (slot, is_whole, is_behind_reference, effect) in effects.into_iter().rev() {
            match effect {
                MirPlaceEffect::End => {}
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign if !is_behind_reference => {
                    if is_whole {
                        state.remove(slot);
                    }
                }
                _ => state.insert(slot),
            }
        }
    }
}

impl BackwardAnalysis for ReadAnalysis<'_> {
    type State = DenseSet<Slot>;

    fn unreached(&self) -> Self::State {
        DenseSet::empty(self.unit.storages().len())
    }

    fn exit(&self) -> Self::State {
        self.unreached()
    }

    fn apply_operation(&self, state: &mut Self::State, _: MirOperationId, operation: &MirOperation) {
        Self::apply_effects(state, |visit| operation.kind().for_each_place_effect(visit));
    }

    fn apply_terminator(&self, state: &mut Self::State, terminator: &MirTerminatorKind) {
        Self::apply_effects(state, |visit| terminator.for_each_place_effect(visit));
    }

    fn apply_edge(&self, state: &mut Self::State, successor: &MirSuccessor<'_>) {
        Self::apply_effects(state, |visit| successor.for_each_place_effect(visit));
    }

    fn join(&self, state: &mut Self::State, incoming: &Self::State) -> bool {
        state.union_with(incoming)
    }
}
