use std::collections::HashSet;

use bray_ir::{MirOperand, MirOperationKind, MirPlace, MirStorageId, MirStorageKind, MirUnit};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};

use super::analysis::{TermAnalysis, TermState};
use super::borrowing::map_borrows;
use super::indices::indices;
use super::names::BodyValueName;
use crate::body::facts::BodyFacts;
use crate::body::loans::is_behind_reference;
use crate::body::paths::MovePathId;
use crate::body::shared::SharedList;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Whether an operand is a constant, a value of the body, or all of a storage, so that terms notice each change of it.
pub(super) fn is_whole(operand: &MirOperand) -> bool {
    match operand {
        MirOperand::Copy(place) | MirOperand::Move(place) => place.projections().is_empty(),
        _ => true,
    }
}

/// Returns the storages whose values decide which place a borrow of `place` leads to: the one with the reference on the
/// way, and those of the indices.
fn supports(facts: &BodyFacts, place: &MirPlace) -> Vec<MovePathId> {
    let paths = facts.move_paths();

    let (storage, projections) = paths.named(place.storage(), place.projections());

    let reference = is_behind_reference(&projections).then_some(storage);

    let indices = indices(&projections).filter_map(|index| match index {
        MirOperand::Copy(place) | MirOperand::Move(place) => Some(place.storage()),
        _ => None,
    });

    reference
        .into_iter()
        .chain(indices)
        .map(|storage| paths.root(storage))
        .collect()
}

/// Whether a storage is an input that is a mutable borrow.
pub(super) fn is_mutable_input(unit: &MirUnit, constants: &SemanticValueStore, storage: MirStorageId) -> bool {
    unit.storage(storage).is_some_and(|storage| {
        matches!(storage.kind(), MirStorageKind::Parameter(_))
            && matches!(
                constants.type_data(storage.ty()),
                TypeData::Borrow { kind: BorrowKind::Mutable, .. }
            )
    })
}

/// Returns the storages that decide which places the borrows of a body lead to.
pub(super) fn all_supports(unit: &MirUnit, facts: &BodyFacts, constants: &SemanticValueStore) -> HashSet<MovePathId> {
    let inputs = unit
        .storages_with_ids()
        .map(|(storage, _)| storage)
        .filter(|storage| is_mutable_input(unit, constants, *storage))
        .map(|storage| facts.move_paths().root(storage));

    unit.operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            // No name stands for a shared borrow of an element at an index.
            MirOperationKind::Borrow { place, kind }
                if *kind == BorrowKind::Mutable || indices(place.projections()).next().is_none() =>
            {
                Some(supports(facts, place))
            }
            _ => None,
        })
        .flatten()
        .chain(inputs)
        .collect()
}

impl TermAnalysis<'_> {
    /// Whether the place that a borrow or raw pointer names is another one once a storage holds another value, because the
    /// storage has the reference on the way to the place, or an index.
    fn leads_through(&self, name: BodyValueName, root: MovePathId) -> bool {
        let operation = match name {
            BodyValueName::MovedInput(input) => return input == root,
            BodyValueName::Reborrow(operation) | BodyValueName::ReborrowAddress(operation) => operation,
            _ => return false,
        };

        let place = self.borrowed_place(operation);

        supports(self.facts, place).contains(&root)
    }

    /// Returns a term in which no borrow names its place by way of a storage. Such a borrow gets the term of what it
    /// reaches now. Nothing names the place of a raw pointer after that.
    pub(super) fn settled(&self, state: &TermState, term: ExecutionCondition, root: MovePathId) -> ExecutionCondition {
        if !self.supports.contains(&root) {
            return term;
        }

        if let ExecutionConditionKind::BodyValue(name @ BodyValueName::ReborrowAddress(_), _) = *term.kind() {
            return if self.leads_through(name, root) {
                ExecutionCondition::unknown()
            } else {
                term
            };
        }

        map_borrows(term, &mut |borrow, term| {
            if self.leads_through(borrow, root) {
                self.observed(state, term.clone())
            } else {
                term.clone()
            }
        })
    }

    /// Settles each term by way of a storage that is about to change.
    pub(super) fn settle(&self, state: &mut TermState, root: MovePathId) {
        if !self.supports.contains(&root) {
            return;
        }

        let changed = |terms: &SharedList<Option<ExecutionCondition>>| {
            terms
                .iter()
                .enumerate()
                .filter_map(|(index, term)| {
                    let term = term.as_ref()?;
                    let settled = self.settled(state, term.clone(), root);

                    (settled != *term).then_some((index, settled))
                })
                .collect::<Vec<_>>()
        };

        let (storages, values) = (changed(&state.storages), changed(&state.values));

        for (index, term) in storages {
            state.storages[index] = Some(term);
        }

        for (index, term) in values {
            state.values[index] = Some(term);
        }
    }
}
