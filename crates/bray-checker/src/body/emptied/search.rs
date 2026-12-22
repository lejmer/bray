use std::collections::BTreeMap;

use bray_ir::{
    MirBlockId, MirOperation, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind,
    MirStorageId, MirSuccessor, MirTerminatorKind, MirUnit,
};
use bray_symbols::{ExecutionProperty, SemanticValueStoreError, TypeId};
use hashbrown::{HashMap, HashSet};

use super::moves::{MovedTypes, RawMove, UnrestoredMove, raw_moves};
use super::point::{Point, lies_in};
use super::temporaries::HandedOn;
use crate::ExecutionCondition;
use crate::body::accesses::{BodyOwnership, source};
use crate::body::dataflow::{BodyLocation, ForwardAnalysis, body_block, body_operation, solve_forward};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::initialization::InitializationAnalysis;
use crate::body::known::ContractCall;
use crate::body::loans::{Loan, LoanId};
use crate::body::obligations::Obligations;
use crate::body::terms::BodyTerms;

/// Finds the values that a body moves out through a raw pointer without knowing exactly from where, and that it doesn't
/// put back before their storage is used, ends or goes back to the caller.
///
/// The body doesn't know which owner lost its value, so each owner that the pointer may lead to must get one back. Until
/// then, nothing may use the storage behind a borrow that the pointer was made from. Memory that only raw pointers reach
/// has no owner that the body can name, so the contracts around the pointers answer for it.
pub fn unrestored_moves<E>(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
    terms: &BodyTerms<'_>,
    types: &MovedTypes<'_, E>,
) -> Result<Vec<UnrestoredMove>, E>
where
    E: From<SemanticValueStoreError>,
{
    let handed_on = HandedOn::new(ownership.unit);
    let moves = raw_moves(ownership, obligations, terms, types, &handed_on)?;

    if moves.is_empty() {
        return Ok(Vec::new());
    }

    Search::new(ownership, obligations, terms, moves, &handed_on)?
        .unrestored(types.needs_cleanup)
        .map_err(E::from)
}

/// Identifies one borrow that a moved value may have been behind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct OwedId(usize);

impl DenseIndex for OwedId {
    fn index(self) -> usize {
        self.0
    }

    fn from_index(index: usize) -> Self {
        Self(index)
    }
}

/// The moves of a body that a forward analysis follows until the body puts a value back.
pub(super) struct Search<'body> {
    pub(super) ownership: &'body BodyOwnership<'body>,
    pub(super) obligations: &'body Obligations<'body>,
    pub(super) moves: Vec<RawMove>,
    /// Each borrow of each move.
    pub(super) owed: Vec<(usize, LoanId)>,
    /// The moves whose value each operation puts back.
    pub(super) restored: HashMap<MirOperationId, Vec<usize>>,
    /// The borrows that only give a raw write its address.
    pub(super) written: HashSet<MirOperationId>,
    /// The storage whose scope ends before an operation, or on the way out of a block.
    pub(super) ended: HashMap<BodyLocation, Vec<MirStorageId>>,
    /// Whether each check that the body decides holds. Control never leaves it the other way.
    decided: &'body BTreeMap<MirBlockId, bool>,
}

impl<'body> Search<'body> {
    fn new(
        ownership: &'body BodyOwnership<'body>,
        obligations: &'body Obligations<'body>,
        terms: &BodyTerms<'_>,
        moves: Vec<RawMove>,
        handed_on: &HandedOn,
    ) -> Result<Self, SemanticValueStoreError> {
        let BodyOwnership { unit, facts, .. } = ownership;

        let owed = moves
            .iter()
            .enumerate()
            .flat_map(|(index, moved)| moved.loans.iter().map(move |loan| (index, *loan)))
            .collect();

        let mut ended = HashMap::<_, Vec<_>>::new();

        for block in facts.order() {
            for end in unit.scope_ends(*block) {
                let location = match body_block(unit, *block).operations().get(end.position()) {
                    Some(operation) => BodyLocation::Operation(*operation),
                    None => BodyLocation::Terminator(*block),
                };

                ended.entry(location).or_default().extend(end.storages());
            }
        }

        let mut search = Self {
            ownership,
            obligations,
            moves,
            owed,
            restored: HashMap::new(),
            written: handed_on.address_only_borrows(unit),
            ended,
            decided: obligations.decided_checks()?,
        };

        for block in facts.order() {
            for id in body_block(unit, *block).operations() {
                let restored = search.restored_by(terms, *id, handed_on)?;

                if !restored.is_empty() {
                    search.restored.insert(*id, restored);
                }
            }
        }

        Ok(search)
    }

    /// Returns the moves whose value an operation puts back through a pointer to the same place.
    fn restored_by(
        &self,
        terms: &BodyTerms<'_>,
        id: MirOperationId,
        handed_on: &HandedOn,
    ) -> Result<Vec<usize>, SemanticValueStoreError> {
        let operation = body_operation(self.ownership.unit, id);

        let pointers = match operation.kind() {
            MirOperationKind::Memory(memory) if memory.kind().is_raw_write() => vec![&memory.operands()[0]],
            MirOperationKind::Memory(_) => Vec::new(),
            _ => match ContractCall::of(operation) {
                Some(call) if call.completes => {
                    let ensured = self.obligations.premises.addressed_values(&call)?.ensured;

                    call.arguments()
                        .into_iter()
                        .zip(ensured)
                        .filter_map(|(argument, ensured)| argument.filter(|_| ensured))
                        .collect()
                }
                _ => Vec::new(),
            },
        };

        let mut restored = Vec::new();

        for pointer in pointers {
            let written = self
                .ownership
                .unit
                .operand_type(pointer)
                .and_then(|ty| (self.ownership.loans.loans.rules.raw_pointer_target)(ty));

            let term = terms.operand_at(BodyLocation::Operation(id), pointer);

            for (index, moved) in self.moves.iter().enumerate() {
                if written == Some(moved.ty) && self.is_same_place(terms, handed_on, &moved.pointer, &term) {
                    restored.push(index);
                }
            }
        }

        Ok(restored)
    }

    /// Whether two pointers address the same place, while the references on the way to it still hold what they held.
    fn is_same_place(
        &self,
        terms: &BodyTerms<'_>,
        handed_on: &HandedOn,
        first: &ExecutionCondition,
        second: &ExecutionCondition,
    ) -> bool {
        if first.contains_unknown() || second.contains_unknown() {
            return false;
        }

        if first == second {
            return true;
        }

        let unit = self.ownership.unit;

        let (Some(first), Some(second)) = (
            handed_on.addressed_borrow(unit, first),
            handed_on.addressed_borrow(unit, second),
        ) else {
            return false;
        };

        let paths = self.ownership.facts.move_paths();

        let [first_place, second_place] = [first, second].map(|borrow| terms.borrowed_place(borrow));

        let (first_storage, first_steps) = paths.named(first_place.storage(), first_place.projections());

        let (second_storage, second_steps) = paths.named(second_place.storage(), second_place.projections());

        first_storage == second_storage
            && first_steps.len() == second_steps.len()
            && first_steps.iter().zip(second_steps.iter()).all(|(left, right)| {
                let (MirProjectionKind::Index(left), MirProjectionKind::Index(right)) = (left.kind(), right.kind())
                else {
                    return left.kind() == right.kind();
                };

                let left = terms.operand_at(BodyLocation::Operation(first), left);

                !left.contains_unknown() && left == terms.operand_at(BodyLocation::Operation(second), right)
            })
    }

    /// Whether the exact borrow of a move decides which places in the storage of an owed value may overlap the value.
    /// Everything that the pointer reaches by way of the same storage lies in the place that this borrow names.
    pub(super) fn is_named_more_exactly(&self, owed: OwedId) -> bool {
        let (moved, loan) = self.owed[owed.index()];

        let loans = &self.ownership.loans.loans;

        self.moves[moved].exact.is_some_and(|exact| {
            exact != loan && loans.loan(exact).place().storage() == loans.loan(loan).place().storage()
        })
    }

    /// Whether a check that the body decides never leaves for a block.
    fn is_never_taken(&self, check: MirBlockId, target: MirBlockId) -> bool {
        self.decided.get(&check).is_some_and(|holds| {
            let MirTerminatorKind::Branch { then_edge, else_edge, .. } =
                body_block(self.ownership.unit, check).terminator().kind()
            else {
                panic!("the asserted check of {check:?} is a branch");
            };

            let taken = if *holds {
                then_edge
            } else {
                else_edge
            };

            taken.target() != target
        })
    }

    pub(super) fn loan(&self, owed: OwedId) -> &'body Loan {
        self.ownership.loans.loans.loan(self.owed[owed.index()].1)
    }

    /// Forgets the owed values whose storage satisfies a condition.
    fn forget(&self, state: &mut DenseSet<OwedId>, gone: impl Fn(&Loan) -> bool) {
        for owed in state.iter().collect::<Vec<_>>() {
            if gone(self.loan(owed)) {
                state.remove(owed);
            }
        }
    }

    /// Forgets the owed values whose storage a scope end or a new value takes the place of.
    fn replace(&self, state: &mut DenseSet<OwedId>, storage: MirStorageId, projections: &[MirProjection]) {
        let (storage, projections) = self.ownership.facts.move_paths().named(storage, projections);

        self.forget(state, |loan| loan.place().storage() == storage && lies_in(loan, &projections));
    }

    pub(super) fn forget_ended(&self, state: &mut DenseSet<OwedId>, location: BodyLocation) {
        for storage in self.ended.get(&location).into_iter().flatten() {
            self.forget(state, |loan| loan.place().storage() == *storage);
        }
    }

    fn unrestored(
        &self,
        needs_cleanup: &dyn Fn(TypeId) -> bool,
    ) -> Result<Vec<UnrestoredMove>, SemanticValueStoreError> {
        let BodyOwnership { unit, facts, loans, .. } = self.ownership;
        let owed = solve_forward(unit, facts, self);
        let initialization = InitializationAnalysis::new(unit, facts);

        let mut found = BTreeMap::new();

        for block in facts.order() {
            let mut points = Vec::new();

            owed.replay(self, unit, *block, |location, state| {
                if !state.is_empty() {
                    points.push((location, state.clone(), None));
                }
            });

            if points.is_empty() {
                continue;
            }

            loans.initialized.replay(&initialization, unit, *block, |location, state| {
                for (at, _, initialized) in &mut points {
                    if *at == location {
                        *initialized = Some(state.clone());
                    }
                }
            });

            for (location, mut state, initialized) in points {
                let initialized = initialized.expect("each point of a block has a state");

                if matches!(location, BodyLocation::Operation(_)) {
                    self.forget_ended(&mut state, location);
                }

                let point = Point {
                    search: self,
                    owed: &owed,
                    location,
                    initialized: &initialized,
                    needs_cleanup,
                };

                for id in point.violations(&state)? {
                    found.entry(self.owed[id.index()].0).or_insert(location);
                }
            }
        }

        Ok(found
            .into_iter()
            .map(|(index, location)| {
                let RawMove { operation, ty, .. } = &self.moves[index];

                UnrestoredMove {
                    moved: source(unit, BodyLocation::Operation(*operation)).expect("a raw move has source"),
                    needed: source(unit, location),
                    ty: *ty,
                }
            })
            .collect())
    }
}

impl ForwardAnalysis for Search<'_> {
    type State = DenseSet<OwedId>;

    fn unreached(&self) -> Self::State {
        DenseSet::empty(self.owed.len())
    }

    fn entry(&self) -> Self::State {
        self.unreached()
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation) {
        if !state.is_empty() {
            self.forget_ended(state, BodyLocation::Operation(id));

            operation.kind().for_each_place_effect(|storage, projections, effect| {
                if effect == MirPlaceEffect::Initialize {
                    self.replace(state, storage, projections);
                }
            });

            if let Some(restored) = self.restored.get(&id) {
                for owed in state.iter().collect::<Vec<_>>() {
                    if restored.contains(&self.owed[owed.index()].0) {
                        state.remove(owed);
                    }
                }
            }
        }

        for (index, (moved, _)) in self.owed.iter().enumerate() {
            if self.moves[*moved].operation == id {
                state.insert(OwedId(index));
            }
        }
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, _: &MirTerminatorKind) {
        self.forget_ended(state, BodyLocation::Terminator(block));
    }

    fn apply_edge(&self, state: &mut Self::State, block: MirBlockId, successor: &MirSuccessor<'_>) {
        let unit = self.ownership.unit;
        let target = successor.target();

        if self.is_never_taken(block, target) || fails(unit, block, target) && ends_with_total_call(unit, block) {
            state.clear();
        }
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        state.union_with(incoming)
    }
}

/// Whether an edge leaves a block because its call failed.
fn fails(unit: &MirUnit, block: MirBlockId, target: MirBlockId) -> bool {
    match body_block(unit, block).terminator().kind() {
        MirTerminatorKind::CheckCallOutcome { completed, panicked, cancelled, .. } => {
            completed.target() != target && [panicked.target(), cancelled.target()].contains(&target)
        }
        _ => false,
    }
}

/// Whether the call at the end of a block never fails.
fn ends_with_total_call(unit: &MirUnit, block: MirBlockId) -> bool {
    body_block(unit, block)
        .operations()
        .last()
        .and_then(|id| ContractCall::of(body_operation(unit, *id)))
        .is_some_and(|call| call.behaviors.body().promises(ExecutionProperty::Total))
}
