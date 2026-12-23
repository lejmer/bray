use std::collections::HashSet;

use bray_ir::{MirOperand, MirOperationKind, MirPlace, MirStorageId, MirStorageKind, MirUnit};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};

use super::analysis::{TermAnalysis, TermState};
use super::borrowing::map_borrows;
use super::indices::indices;
use super::names::BodyValueName;
use super::renaming::is_dereference;
use crate::body::facts::BodyFacts;
use crate::body::loans::{is_behind_reference, reference_depth};
use crate::body::paths::MovePathId;
use crate::body::shared::SharedList;
use crate::execution_guarantees::parts::TermStep;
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

/// Whether a body borrows a place behind more than one reference.
pub(super) fn borrows_behind_references(unit: &MirUnit, facts: &BodyFacts) -> bool {
    let paths = facts.move_paths();

    unit.operations().iter().any(|operation| match operation.kind() {
        MirOperationKind::Borrow { place, .. } => {
            reference_depth(&paths.named(place.storage(), place.projections()).1) > 1
        }
        _ => false,
    })
}

/// A place that gets another value, as far as terms can name it.
pub(super) struct ChangedPlace {
    pub(super) root: MovePathId,
    /// The steps that lead from the root to the place. The term of a reference stands for what it reaches, so no step
    /// tells the two apart.
    pub(super) steps: Vec<TermStep>,
    /// How many references lie on the way from the root to the place.
    pub(super) references: usize,
    /// Whether the steps lead all the way to the place.
    pub(super) exact: bool,
}

impl ChangedPlace {
    /// Whether a new value here can be a new value of `inner` too, because that place is this one or lies in it.
    fn contains(&self, inner: &Self) -> bool {
        self.root == inner.root
            && self.references <= inner.references
            && (self.steps.len() <= inner.steps.len() || !inner.exact)
            && self.steps.iter().zip(&inner.steps).all(|steps| match steps {
                (TermStep::Part(part), TermStep::Part(other)) => part == other,
                _ => true,
            })
    }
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

    /// Whether the place that a borrow or raw pointer names is another one once `changed` gets another value, because a
    /// reference behind the first one on the way lies there. Any place can change when `changed` is `None`.
    fn leads_behind(&self, state: &TermState, name: BodyValueName, changed: Option<&ChangedPlace>) -> bool {
        let (BodyValueName::Reborrow(operation) | BodyValueName::ReborrowAddress(operation)) = name else {
            return false;
        };

        let place = self.borrowed_place(operation);

        let (storage, projections) = self.facts.move_paths().named(place.storage(), place.projections());

        projections
            .iter()
            .enumerate()
            .filter(|(_, projection)| is_dereference(projection))
            .skip(1)
            .any(|(reference, _)| {
                let inner = self.changed_place(state, storage, &projections[..reference]);

                match (changed, inner) {
                    (Some(changed), Some(inner)) => changed.contains(&inner),
                    _ => true,
                }
            })
    }

    /// Returns a term in which no borrow names its place by way of a storage. Such a borrow gets the term of what it
    /// reaches now. Nothing names the place of a raw pointer after that.
    pub(super) fn settled(&self, state: &TermState, term: ExecutionCondition, root: MovePathId) -> ExecutionCondition {
        if self.supports.contains(&root) {
            self.settled_where(state, term, &|name| self.leads_through(name, root))
        } else {
            term
        }
    }

    /// Returns a term in which no borrow names its place by way of a reference that lies in `changed`, behind another
    /// reference.
    pub(super) fn settled_behind(
        &self,
        state: &TermState,
        term: ExecutionCondition,
        changed: Option<&ChangedPlace>,
    ) -> ExecutionCondition {
        if self.borrows_behind_references {
            self.settled_where(state, term, &|name| self.leads_behind(state, name, changed))
        } else {
            term
        }
    }

    fn settled_where(
        &self,
        state: &TermState,
        term: ExecutionCondition,
        is_outdated: &dyn Fn(BodyValueName) -> bool,
    ) -> ExecutionCondition {
        if let ExecutionConditionKind::BodyValue(name @ BodyValueName::ReborrowAddress(_), _) = *term.kind() {
            return if is_outdated(name) {
                ExecutionCondition::unknown()
            } else {
                term
            };
        }

        map_borrows(term, &mut |borrow, term| {
            if is_outdated(borrow) {
                self.observed(state, term.clone())
            } else {
                term.clone()
            }
        })
    }

    /// Settles each term by way of a storage that is about to change.
    pub(super) fn settle(&self, state: &mut TermState, root: MovePathId) {
        if self.supports.contains(&root) {
            self.settle_with(state, |state, term| self.settled(state, term, root));
        }
    }

    /// Settles each term by way of a reference in a place that is about to change, behind another reference.
    pub(super) fn settle_behind(&self, state: &mut TermState, changed: Option<&ChangedPlace>) {
        if self.borrows_behind_references {
            self.settle_with(state, |state, term| self.settled_behind(state, term, changed));
        }
    }

    fn settle_with(
        &self,
        state: &mut TermState,
        settled: impl Fn(&TermState, ExecutionCondition) -> ExecutionCondition,
    ) {
        let changed = |terms: &SharedList<Option<ExecutionCondition>>| {
            terms
                .iter()
                .enumerate()
                .filter_map(|(index, term)| {
                    let term = term.as_ref()?;
                    let settled = settled(state, term.clone());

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
