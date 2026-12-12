use bray_ir::{
    MirBlockId, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection,
    MirProjectionKind, MirStorageId, MirSuccessor, MirTerminatorKind, MirUnit, MirValueId,
};
use bray_symbols::{BorrowKind, TypeId};
use hashbrown::HashMap;

use super::dataflow::{BodyLocation, ForwardAnalysis, solve_backward, solve_forward};
use super::dense::{DenseIndex, DenseSet};
use super::facts::BodyFacts;
use super::liveness::{LivenessAnalysis, LivenessState};

/// One loan of a body: the borrow that one borrow operation creates.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LoanId(u32);

impl DenseIndex for LoanId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("loan ids fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX loans"))
    }
}

/// What one loan borrows and how.
#[derive(Clone, Debug)]
pub struct Loan {
    operation: MirOperationId,
    place: MirPlace,
    kind: BorrowKind,
}

impl Loan {
    /// Returns the borrow operation that creates the loan.
    pub const fn operation(&self) -> MirOperationId {
        self.operation
    }

    /// Returns the borrowed place.
    pub const fn place(&self) -> &MirPlace {
        &self.place
    }

    /// Returns whether the loan shares or excludes access to its place.
    pub const fn kind(&self) -> BorrowKind {
        self.kind
    }

    fn goes_through_reference(&self) -> bool {
        self.place
            .projections()
            .iter()
            .any(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
    }
}

/// The loans of one body, one for each borrow operation.
#[derive(Clone, Debug)]
pub struct Loans {
    loans: Box<[Loan]>,
    created: HashMap<MirValueId, LoanId>,
    through_reference: HashMap<MirStorageId, Box<[LoanId]>>,
    storage_carries: Box<[bool]>,
    value_carries: Box<[bool]>,
}

impl Loans {
    /// Collects the loans of one body. `carries_borrows` says whether a value of a type can contain a borrow. A storage
    /// or value whose type can't holds no loan, even when it is computed from values that do.
    pub fn new(unit: &MirUnit, carries_borrows: &dyn Fn(TypeId) -> bool) -> Self {
        let mut loans = Vec::new();
        let mut created = HashMap::new();
        let mut through_reference = HashMap::<_, Vec<_>>::new();

        for (operation_id, operation) in unit.operations_with_ids() {
            let MirOperationKind::Borrow { kind, place } = operation.kind() else {
                continue;
            };

            let loan = LoanId::from_index(loans.len());

            let result = operation
                .result()
                .unwrap_or_else(|| panic!("borrow {operation_id:?} produces its borrow value"));

            loans.push(Loan {
                operation: operation_id,
                place: place.clone(),
                kind: *kind,
            });

            created.insert(result, loan);

            if loans[loan.index()].goes_through_reference() {
                through_reference.entry(place.storage()).or_default().push(loan);
            }
        }

        Self {
            loans: loans.into_boxed_slice(),
            created,
            through_reference: through_reference
                .into_iter()
                .map(|(storage, loans)| (storage, loans.into_boxed_slice()))
                .collect(),
            storage_carries: unit.storages().iter().map(|storage| carries_borrows(storage.ty())).collect(),
            value_carries: unit.values().iter().map(|value| carries_borrows(value.ty())).collect(),
        }
    }

    /// Returns the number of loans.
    pub const fn len(&self) -> usize {
        self.loans.len()
    }

    /// Returns whether the body borrows nothing.
    pub const fn is_empty(&self) -> bool {
        self.loans.is_empty()
    }

    /// Returns one loan.
    pub fn loan(&self, loan: LoanId) -> &Loan {
        &self.loans[loan.index()]
    }

    fn created_by(&self, value: MirValueId) -> Option<LoanId> {
        self.created.get(&value).copied()
    }

    fn through_reference(&self, storage: MirStorageId) -> &[LoanId] {
        self.through_reference.get(&storage).map_or(&[], |loans| loans)
    }

    fn storage_carries(&self, storage: MirStorageId) -> bool {
        self.storage_carries[slot(storage.slot())]
    }

    fn value_carries(&self, value: MirValueId) -> bool {
        self.value_carries[slot(value.slot())]
    }
}

/// Which loans each storage and value may hold at one point of a body.
///
/// A holder holds a loan when its value may contain the borrow or a value derived from it. A loan is active where some
/// live holder holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoanState {
    storages: Box<[DenseSet<LoanId>]>,
    values: Box<[DenseSet<LoanId>]>,
}

impl LoanState {
    fn empty(unit: &MirUnit, loans: &Loans) -> Self {
        Self {
            storages: vec![DenseSet::empty(loans.len()); unit.storages().len()].into_boxed_slice(),
            values: vec![DenseSet::empty(loans.len()); unit.values().len()].into_boxed_slice(),
        }
    }

    /// Returns the loans a storage may hold.
    pub fn storage_loans(&self, storage: MirStorageId) -> &DenseSet<LoanId> {
        &self.storages[slot(storage.slot())]
    }

    /// Returns the loans a value may hold.
    pub fn value_loans(&self, value: MirValueId) -> &DenseSet<LoanId> {
        &self.values[slot(value.slot())]
    }

    /// Returns the loans some live holder may hold.
    pub fn active(&self, unit: &MirUnit, loans: &Loans, liveness: &LivenessState) -> DenseSet<LoanId> {
        let mut active = DenseSet::empty(loans.len());

        for (storage, _) in unit.storages_with_ids() {
            if liveness.is_storage_live(storage) {
                active.union_with(self.storage_loans(storage));
            }
        }

        for (index, held) in self.values.iter().enumerate() {
            let value =
                MirValueId::from_slot(unit.entry().unit(), u32::try_from(index).expect("MIR value slots fit in u32"));

            if liveness.is_value_live(value) {
                active.union_with(held);
            }
        }

        active
    }

    fn storage_mut(&mut self, storage: MirStorageId) -> &mut DenseSet<LoanId> {
        &mut self.storages[slot(storage.slot())]
    }

    /// Adds `held` to what a storage holds, unless its type can't carry a borrow.
    fn hold_in_storage(&mut self, loans: &Loans, storage: MirStorageId, held: &DenseSet<LoanId>) {
        if loans.storage_carries(storage) {
            self.storage_mut(storage).union_with(held);
        }
    }

    /// Sets what a value holds, unless its type can't carry a borrow.
    fn hold_in_value(&mut self, loans: &Loans, value: MirValueId, held: DenseSet<LoanId>) {
        if loans.value_carries(value) {
            self.values[slot(value.slot())] = held;
        }
    }

    /// Returns the loans an operand's value may hold.
    fn operand_loans(&self, loans: &Loans, operand: &MirOperand, into: &mut DenseSet<LoanId>) {
        match operand {
            MirOperand::Value(value) => {
                into.union_with(self.value_loans(*value));
            }
            MirOperand::Copy(place) | MirOperand::Move(place) => self.place_loans(loans, place, into),
            MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {}
        }
    }

    /// Returns the loans a value read from a place may hold.
    ///
    /// A place behind a reference reads the storage the reference's loans borrow, and whatever that storage holds.
    fn place_loans(&self, loans: &Loans, place: &MirPlace, into: &mut DenseSet<LoanId>) {
        into.union_with(self.storage_loans(place.storage()));

        if is_behind_reference(place.projections()) {
            self.close_over_referents(loans, into);
        }
    }

    /// Adds what the storage borrowed by each loan in `held` holds, until nothing changes.
    pub(super) fn close_over_referents(&self, loans: &Loans, held: &mut DenseSet<LoanId>) {
        let mut pending = held.iter().collect::<Vec<_>>();

        while let Some(loan) = pending.pop() {
            for reached in self.storage_loans(loans.loan(loan).place().storage()).iter() {
                if !held.contains(reached) {
                    held.insert(reached);
                    pending.push(reached);
                }
            }
        }
    }

    /// Records a write of `written` into a place.
    fn write(
        &mut self,
        loans: &Loans,
        storage: MirStorageId,
        projections: &[MirProjection],
        written: &DenseSet<LoanId>,
    ) {
        if is_behind_reference(projections) {
            let mut reached = self.storage_loans(storage).clone();

            self.close_over_referents(loans, &mut reached);
            self.hold_in_storage(loans, storage, written);

            for loan in reached.iter() {
                self.hold_in_storage(loans, loans.loan(loan).place().storage(), written);
            }
        } else if projections.is_empty() {
            self.replace(loans, storage, written.clone());
        } else {
            self.hold_in_storage(loans, storage, written);
        }
    }

    /// Replaces a storage's whole value.
    ///
    /// Loans through the old value's reference borrow from storage the new value no longer reaches, so they end. A
    /// value that still borrows from that storage also holds the loan the reference came from.
    fn replace(&mut self, loans: &Loans, storage: MirStorageId, value: DenseSet<LoanId>) {
        if loans.storage_carries(storage) {
            *self.storage_mut(storage) = value;
        }

        for loan in loans.through_reference(storage) {
            for held in self.storages.iter_mut().chain(self.values.iter_mut()) {
                held.remove(*loan);
            }
        }
    }
}

/// Tracks which storage and values may hold each loan.
#[derive(Clone, Copy)]
pub struct LoanAnalysis<'body> {
    unit: &'body MirUnit,
    loans: &'body Loans,
}

impl<'body> LoanAnalysis<'body> {
    /// Prepares the analysis of one body.
    pub const fn new(unit: &'body MirUnit, loans: &'body Loans) -> Self {
        Self { unit, loans }
    }

    fn apply_effects(
        &self,
        state: &mut LoanState,
        written: &DenseSet<LoanId>,
        visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        visit(&mut |storage, projections, effect| match effect {
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign => {
                state.write(self.loans, storage, projections, written)
            }
            MirPlaceEffect::Move | MirPlaceEffect::End if projections.is_empty() => {
                state.replace(self.loans, storage, DenseSet::empty(self.loans.len()));
            }
            MirPlaceEffect::Read
            | MirPlaceEffect::Move
            | MirPlaceEffect::Borrow(_)
            | MirPlaceEffect::Update
            | MirPlaceEffect::End => {}
        });
    }
}

impl ForwardAnalysis for LoanAnalysis<'_> {
    type State = LoanState;

    fn unreached(&self) -> Self::State {
        LoanState::empty(self.unit, self.loans)
    }

    fn entry(&self) -> Self::State {
        LoanState::empty(self.unit, self.loans)
    }

    fn apply_operation(&self, state: &mut Self::State, _: MirOperationId, operation: &MirOperation) {
        let mut incoming = DenseSet::empty(self.loans.len());

        operation
            .kind()
            .for_each_operand(|operand| state.operand_loans(self.loans, operand, &mut incoming));

        if let MirOperationKind::Borrow { place, .. } = operation.kind() {
            let result = operation.result().expect("a borrow produces its borrow value");

            state.place_loans(self.loans, place, &mut incoming);
            incoming.insert(self.loans.created_by(result).expect("every borrow creates a loan"));
        }

        self.apply_effects(state, &incoming, |visit| operation.kind().for_each_place_effect(visit));

        if matches!(operation.kind(), MirOperationKind::Call(_)) {
            // A callee may store anything its arguments hold behind the mutable borrows it receives.
            let mut reached = incoming.clone();

            state.close_over_referents(self.loans, &mut reached);

            for loan in reached
                .iter()
                .filter(|loan| self.loans.loan(*loan).kind() == BorrowKind::Mutable)
            {
                state.hold_in_storage(self.loans, self.loans.loan(loan).place().storage(), &incoming);
            }
        }

        if let Some(result) = operation.result() {
            state.hold_in_value(self.loans, result, incoming);
        }
    }

    fn apply_terminator(&self, _: &mut Self::State, _: MirBlockId, _: &MirTerminatorKind) {}

    fn apply_edge(&self, state: &mut Self::State, _: MirBlockId, successor: &MirSuccessor<'_>) {
        let target = self
            .unit
            .block(successor.target())
            .unwrap_or_else(|| panic!("successor {:?} belongs to its body", successor.target()));

        let arguments = successor
            .arguments()
            .iter()
            .map(|argument| {
                let mut held = DenseSet::empty(self.loans.len());

                state.operand_loans(self.loans, argument, &mut held);

                held
            })
            .collect::<Vec<_>>();

        self.apply_effects(state, &DenseSet::empty(self.loans.len()), |visit| {
            successor.for_each_place_effect(visit);
        });

        for (parameter, held) in target.parameters().iter().zip(arguments) {
            state.hold_in_value(self.loans, *parameter, held);
        }
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        let mut changed = false;

        for (held, incoming) in state.storages.iter_mut().zip(&incoming.storages) {
            changed |= held.union_with(incoming);
        }

        for (held, incoming) in state.values.iter_mut().zip(&incoming.values) {
            changed |= held.union_with(incoming);
        }

        changed
    }
}

/// An access to a place that an active loan forbids.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoanConflict {
    /// Where the access happens.
    pub location: BodyLocation,
    /// The active loan the access conflicts with.
    pub loan: LoanId,
    /// The accessed storage.
    pub storage: MirStorageId,
    /// The projections from the storage to the accessed place.
    pub projections: Box<[MirProjection]>,
    /// What the access does to the place.
    pub effect: MirPlaceEffect,
}

/// Finds every access that conflicts with a loan active at its location.
///
/// An access that reads its place conflicts with the loans active before it. An access that writes or ends its place
/// conflicts with the loans still active after it, because the operation reads its operands before it writes. Ending a
/// value counts as a use of the loans it holds when `end_reads` says its cleanup can observe it.
pub fn loan_conflicts(
    unit: &MirUnit,
    facts: &BodyFacts,
    loans: &Loans,
    end_reads: &dyn Fn(MirStorageId) -> bool,
) -> Vec<LoanConflict> {
    let loan_analysis = LoanAnalysis::new(unit, loans);
    let loan_results = solve_forward(unit, facts, &loan_analysis);
    let liveness_analysis = LivenessAnalysis::new(unit, end_reads);
    let liveness_results = solve_backward(unit, facts, &liveness_analysis);
    let mut conflicts = Vec::new();

    for block in facts.order() {
        let mut held = Vec::new();
        let mut live = Vec::new();

        loan_results.replay(&loan_analysis, unit, *block, |_, state| held.push(state.clone()));

        liveness_results.replay(&liveness_analysis, unit, facts, *block, |location, state| {
            live.push((location, state.clone()))
        });

        let active = held
            .iter()
            .zip(&live)
            .map(|(held, (_, live))| held.active(unit, loans, live))
            .collect::<Vec<_>>();

        let block_data = unit
            .block(*block)
            .unwrap_or_else(|| panic!("ordered {block:?} belongs to its body"));

        for (index, operation_id) in block_data.operations().iter().enumerate() {
            let operation = unit
                .operation(*operation_id)
                .unwrap_or_else(|| panic!("MIR block lists missing operation {operation_id:?}"));

            let created = operation.result().and_then(|result| loans.created_by(result));

            operation.kind().for_each_place_effect(|storage, projections, effect| {
                let active = if reads(effect) {
                    &active[index]
                } else {
                    &active[index + 1]
                };

                for loan in active.iter().filter(|loan| Some(*loan) != created) {
                    if forbids(loans.loan(loan), storage, projections, effect) {
                        conflicts.push(LoanConflict {
                            location: live[index].0,
                            loan,
                            storage,
                            projections: projections.into(),
                            effect,
                        });
                    }
                }
            });
        }

        let terminator = block_data.terminator().kind();
        let before = active.last().expect("a block's terminator has a state");

        let mut check = |storage, projections: &[MirProjection], effect, active: &DenseSet<LoanId>| {
            for loan in active.iter() {
                if forbids(loans.loan(loan), storage, projections, effect) {
                    conflicts.push(LoanConflict {
                        location: BodyLocation::Terminator(*block),
                        loan,
                        storage,
                        projections: projections.into(),
                        effect,
                    });
                }
            }
        };

        terminator.for_each_place_effect(|storage, projections, effect| check(storage, projections, effect, before));

        let leaving = held.last().expect("a block's terminator has a state");

        terminator.for_each_successor_edge(|successor| {
            let after = leaving.active(unit, loans, liveness_results.entry(successor.target()));

            successor.for_each_place_effect(|storage, projections, effect| {
                check(
                    storage,
                    projections,
                    effect,
                    if reads(effect) {
                        before
                    } else {
                        &after
                    },
                );
            });
        });
    }

    conflicts
}

/// Returns whether an effect uses the place's current value, so it happens before the operation's writes.
const fn reads(effect: MirPlaceEffect) -> bool {
    matches!(
        effect,
        MirPlaceEffect::Read | MirPlaceEffect::Move | MirPlaceEffect::Borrow(_) | MirPlaceEffect::Update
    )
}

/// Returns whether an access conflicts with an active loan.
fn forbids(loan: &Loan, storage: MirStorageId, projections: &[MirProjection], effect: MirPlaceEffect) -> bool {
    let borrowed = loan.place().projections();

    if loan.place().storage() != storage || !may_overlap(borrowed, projections) {
        return false;
    }

    let replaces_reference = matches!(
        effect,
        MirPlaceEffect::Initialize | MirPlaceEffect::Assign | MirPlaceEffect::End
    ) && is_behind_reference(&borrowed[projections.len().min(borrowed.len())..])
        && projections.len() <= borrowed.len();

    if replaces_reference {
        // Writing or ending a reference leaves the storage it reaches alone.
        return false;
    }

    match loan.kind() {
        BorrowKind::Mutable => true,
        BorrowKind::Shared => !matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(BorrowKind::Shared)),
    }
}

/// Returns whether two places of the same storage may reach overlapping storage.
///
/// Places overlap unless they step into provably different parts at some projection. Element positions from different
/// ends and indexes are never proven apart here.
fn may_overlap(first: &[MirProjection], second: &[MirProjection]) -> bool {
    for (first, second) in first.iter().zip(second) {
        match (first.kind(), second.kind()) {
            (first, second) if first == second => {}
            (MirProjectionKind::Field(first), MirProjectionKind::Field(second)) if first != second => return false,
            (MirProjectionKind::TupleField(first), MirProjectionKind::TupleField(second))
            | (MirProjectionKind::ElementFromStart(first), MirProjectionKind::ElementFromStart(second))
            | (MirProjectionKind::ElementFromEnd(first), MirProjectionKind::ElementFromEnd(second))
                if first != second =>
            {
                return false;
            }
            (
                MirProjectionKind::ActiveUnionPayloadField { variant: first_variant, field: first },
                MirProjectionKind::ActiveUnionPayloadField { variant: second_variant, field: second },
            ) if first_variant == second_variant && first != second => return false,
            _ => return true,
        }
    }

    true
}

fn is_behind_reference(projections: &[MirProjection]) -> bool {
    projections
        .iter()
        .any(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
}

fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirEdge, MirOperand, MirPlace, MirPlaceEffect, MirStorageId, MirStorageKind, MirUnit};
    use bray_symbols::BorrowKind;

    use super::{Loans, loan_conflicts};
    use crate::body::facts::BodyFacts;
    use crate::body::test_support::{Body, RETURN, branch, goto};

    fn conflicts(unit: &MirUnit) -> Vec<(MirStorageId, MirPlaceEffect)> {
        let facts = BodyFacts::new(unit);
        let loans = Loans::new(unit, &|_| true);

        loan_conflicts(unit, &facts, &loans, &|_| false)
            .into_iter()
            .map(|conflict| (conflict.storage, conflict.effect))
            .collect()
    }

    /// Builds a body with a parameter, the storage it borrows, and a holder for the borrow.
    fn body() -> (Body, MirPlace, MirPlace, MirPlace, MirPlace) {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let borrowed = body.storage(MirStorageKind::Local);
        let holder = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        (body, parameter, borrowed, holder, sink)
    }

    #[test]
    fn a_write_conflicts_with_a_shared_loan_only_while_the_loan_is_used() {
        for used_after in [true, false] {
            let (mut body, parameter, borrowed, holder, sink) = body();

            let entry = body.block();

            body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));

            let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

            body.store(entry, &holder, MirOperand::Value(borrow));
            body.store(entry, &borrowed, MirOperand::Copy(parameter));

            if used_after {
                body.store(entry, &sink, MirOperand::Copy(holder));
            }

            body.end(entry, RETURN);

            let expected = if used_after {
                vec![(borrowed.storage(), MirPlaceEffect::Initialize)]
            } else {
                Vec::new()
            };

            assert_eq!(conflicts(&body.finish(entry)), expected);
        }
    }

    #[test]
    fn a_loan_used_on_one_path_does_not_restrict_another() {
        for joined in [false, true] {
            let (mut body, parameter, borrowed, holder, sink) = body();

            let [entry, using, writing, join] = [body.block(), body.block(), body.block(), body.block()];

            body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));

            let borrow = body.borrow(entry, BorrowKind::Mutable, &borrowed);

            body.store(entry, &holder, MirOperand::Value(borrow));
            body.end(entry, branch(&parameter, MirEdge::new(using, []), MirEdge::new(writing, [])));
            body.store(using, &sink, MirOperand::Copy(holder.clone()));
            body.end(using, RETURN);
            body.store(writing, &borrowed, MirOperand::Copy(parameter));

            body.end(
                writing,
                if joined {
                    goto(join)
                } else {
                    RETURN
                },
            );

            body.store(join, &sink, MirOperand::Copy(holder));
            body.end(join, RETURN);

            let expected = if joined {
                vec![(borrowed.storage(), MirPlaceEffect::Initialize)]
            } else {
                Vec::new()
            };

            assert_eq!(conflicts(&body.finish(entry)), expected);
        }
    }

    #[test]
    fn a_loan_of_one_part_leaves_the_other_parts_free() {
        for (written, conflicting) in [(Some(1), false), (Some(0), true), (None, true)] {
            let (mut body, parameter, borrowed, holder, sink) = body();

            let entry = body.block();

            body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));

            let borrow = body.borrow(entry, BorrowKind::Mutable, &body.part(&borrowed, 0));

            body.store(entry, &holder, MirOperand::Value(borrow));

            let target = written.map_or_else(|| borrowed.clone(), |ordinal| body.part(&borrowed, ordinal));

            body.store(entry, &target, MirOperand::Copy(parameter));
            body.store(entry, &sink, MirOperand::Copy(holder));
            body.end(entry, RETURN);

            let expected = if conflicting {
                vec![(borrowed.storage(), MirPlaceEffect::Initialize)]
            } else {
                Vec::new()
            };

            assert_eq!(conflicts(&body.finish(entry)), expected);
        }
    }

    #[test]
    fn a_holder_that_gets_a_new_borrow_stops_holding_the_old_one() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let other = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &other, MirOperand::Copy(parameter.clone()));

        let first = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &holder, MirOperand::Value(first));
        body.store(entry, &sink, MirOperand::Copy(holder.clone()));

        let second = body.borrow(entry, BorrowKind::Shared, &other);

        body.store(entry, &holder, MirOperand::Value(second));
        body.store(entry, &borrowed, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Copy(holder));
        body.end(entry, RETURN);

        assert_eq!(conflicts(&body.finish(entry)), []);
    }

    #[test]
    fn ending_borrowed_storage_conflicts_with_a_loan_still_in_use() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter));

        let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &holder, MirOperand::Value(borrow));
        body.destroy(entry, &borrowed);
        body.store(entry, &sink, MirOperand::Copy(holder));
        body.end(entry, RETURN);

        assert_eq!(conflicts(&body.finish(entry)), [(borrowed.storage(), MirPlaceEffect::End)]);
    }

    #[test]
    fn a_borrow_stored_behind_a_mutable_reference_stays_active_while_its_new_holder_lives() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let container = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &container, MirOperand::Copy(parameter.clone()));

        let reference = body.borrow(entry, BorrowKind::Mutable, &container);

        body.store(entry, &holder, MirOperand::Value(reference));

        let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &body.deref(&holder), MirOperand::Value(borrow));
        body.store(entry, &borrowed, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Copy(container));
        body.end(entry, RETURN);

        assert_eq!(
            conflicts(&body.finish(entry)),
            [(borrowed.storage(), MirPlaceEffect::Initialize)]
        );
    }
}
