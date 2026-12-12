use std::collections::BTreeSet;

use bray_ir::{
    MirAsyncOperation, MirBlockId, MirFrameComposition, MirOperand, MirOperation, MirOperationId, MirOperationKind,
    MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirSuccessor, MirTerminatorKind, MirUnit,
    MirValueId,
};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData, TypeId};
use hashbrown::{HashMap, HashSet};

use super::dataflow::{ForwardAnalysis, ForwardResults, solve_forward};
use super::dense::{DenseIndex, DenseRows, DenseSet};
use super::facts::BodyFacts;
use super::paths::MovePaths;
use super::terms::value_id;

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
    carries_borrows: bool,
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

    /// Returns whether the borrowed place can contain borrows itself.
    pub(super) const fn carries_borrows(&self) -> bool {
        self.carries_borrows
    }
}

/// A storage or value that can hold borrows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Holder {
    Storage(MirStorageId),
    Value(MirValueId),
}

/// The loans of one body, one for each borrow of the program, and what can hold them.
///
/// A pointer that lowering makes to reach a place is no borrow of the program. An access through it is an access to the
/// place it addresses, so such a pointer creates no loan and holds none. A borrow of a place behind a shared reference
/// creates no loan either. Nothing can change that place while the reference's own borrow lasts, and the new borrow
/// holds that one too.
#[derive(Clone)]
pub struct Loans<'body> {
    unit: &'body MirUnit,
    carries_borrows: &'body dyn Fn(TypeId) -> bool,
    loans: Box<[Loan]>,
    created: HashMap<MirValueId, LoanId>,
    borrowed: HashMap<MirStorageId, Box<[LoanId]>>,
    holders: Box<[Holder]>,
    /// The position in `holders` of each storage and value that can hold a borrow.
    storage_rows: Box<[Option<usize>]>,
    value_rows: Box<[Option<usize>]>,
}

impl<'body> Loans<'body> {
    /// Collects the loans of one body. `carries_borrows` says whether a value of a type can contain a borrow. A storage
    /// or value whose type can't holds no loan, even when it is computed from values that do.
    pub fn new(
        unit: &'body MirUnit,
        facts: &BodyFacts,
        values: &SemanticValueStore,
        carries_borrows: &'body dyn Fn(TypeId) -> bool,
    ) -> Self {
        let addresses = |storage| unit.storage(storage).is_some_and(|storage| storage.addresses().is_some());

        let pointers = unit
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                MirOperationKind::Store { destination, value: MirOperand::Value(value), .. }
                    if destination.projections().is_empty() && addresses(destination.storage()) =>
                {
                    Some(*value)
                }
                _ => None,
            })
            .collect::<HashSet<_>>();

        let is_shared_reference = |projection: &MirProjection| {
            matches!(projection.kind(), MirProjectionKind::Dereference)
                && matches!(
                    values.type_data(projection.source_type()),
                    TypeData::Borrow { kind: BorrowKind::Shared, .. }
                )
        };

        let mut loans = Vec::new();
        let mut created = HashMap::new();
        let mut borrowed = HashMap::<_, Vec<_>>::new();

        for (operation_id, operation) in unit.operations_with_ids() {
            let MirOperationKind::Borrow { kind, place } = operation.kind() else {
                continue;
            };

            let result = operation
                .result()
                .unwrap_or_else(|| panic!("borrow {operation_id:?} produces its borrow value"));

            // A storage policy borrows the storage it manages only to return the pointer to the target.
            let reaches_target = place
                .projections()
                .last()
                .is_some_and(|projection| matches!(projection.kind(), MirProjectionKind::OwnedStorage));

            if reaches_target || pointers.contains(&result) {
                continue;
            }

            let (storage, projections) = facts.move_paths().named(place.storage(), place.projections());

            if projections.iter().any(is_shared_reference) {
                continue;
            }

            let loan = LoanId::from_index(loans.len());

            created.insert(result, loan);
            borrowed.entry(storage).or_default().push(loan);

            loans.push(Loan {
                operation: operation_id,
                place: MirPlace::new(storage, projections.iter().cloned(), place.ty()),
                kind: *kind,
                carries_borrows: carries_borrows(place.ty()),
            });
        }

        let mut holders = Vec::new();

        let mut row = |holder, carries: bool| {
            carries.then(|| {
                holders.push(holder);

                holders.len() - 1
            })
        };

        let storage_rows = unit
            .storages_with_ids()
            .map(|(id, storage)| {
                row(
                    Holder::Storage(id),
                    storage.addresses().is_none() && carries_borrows(storage.ty()),
                )
            })
            .collect();

        let value_rows = unit
            .values()
            .iter()
            .enumerate()
            .map(|(index, value)| row(Holder::Value(value_id(unit.unit(), index)), carries_borrows(value.ty())))
            .collect();

        Self {
            unit,
            carries_borrows,
            loans: loans.into_boxed_slice(),
            created,
            borrowed: borrowed
                .into_iter()
                .map(|(storage, loans)| (storage, loans.into_boxed_slice()))
                .collect(),
            holders: holders.into_boxed_slice(),
            storage_rows,
            value_rows,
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

    /// Returns the loan that a borrow operation creates, from its result.
    pub(super) fn created_by(&self, value: MirValueId) -> Option<LoanId> {
        self.created.get(&value).copied()
    }

    /// Returns the loans of a storage and its parts, including what is behind references in it.
    pub(super) fn borrowing(&self, storage: MirStorageId) -> &[LoanId] {
        self.borrowed.get(&storage).map_or(&[], |loans| loans)
    }

    /// Returns whether a value of a type can contain a borrow.
    pub(super) fn carries_borrows(&self, ty: TypeId) -> bool {
        (self.carries_borrows)(ty)
    }

    /// Returns whether the value of a place can contain a borrow.
    pub(super) fn can_hold(&self, storage: MirStorageId, projections: &[MirProjection]) -> bool {
        let ty = projections.last().map_or_else(
            || {
                self.unit
                    .storage(storage)
                    .expect("an accessed storage belongs to its body")
                    .ty()
            },
            MirProjection::result_type,
        );

        self.carries_borrows(ty)
    }

    fn storage_row(&self, storage: MirStorageId) -> Option<usize> {
        self.storage_rows[slot(storage.slot())]
    }

    fn value_row(&self, value: MirValueId) -> Option<usize> {
        self.value_rows[slot(value.slot())]
    }
}

/// Which loans each storage and value may hold at one point of a body.
///
/// A holder holds a loan when its value may contain the borrow or a value derived from it. A loan is active where some
/// live holder holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoanState {
    held: DenseRows<LoanId>,
}

impl LoanState {
    fn empty(loans: &Loans<'_>) -> Self {
        Self {
            held: DenseRows::empty(loans.holders.len(), loans.len()),
        }
    }

    /// Returns what keeps a loan active while the body still uses it.
    ///
    /// That is everything that may hold the loan. A storage that holds it is in use as long as the storage is borrowed,
    /// so what may hold such a borrow counts too.
    pub(super) fn holders(&self, loans: &Loans<'_>, loan: LoanId) -> Vec<Holder> {
        let mut holders = Vec::new();
        let mut seen = DenseSet::empty(loans.len());
        let mut pending = vec![loan];

        seen.insert(loan);

        while let Some(loan) = pending.pop() {
            for (row, holder) in loans.holders.iter().enumerate() {
                if !self.held.contains(row, loan) {
                    continue;
                }

                holders.push(*holder);

                let Holder::Storage(storage) = holder else {
                    continue;
                };

                for around in loans.borrowing(*storage) {
                    if loans.loan(*around).carries_borrows() && !seen.contains(*around) {
                        seen.insert(*around);
                        pending.push(*around);
                    }
                }
            }
        }

        holders
    }

    /// Adds the loans a storage may hold to `into`.
    pub(super) fn add_storage_loans(&self, loans: &Loans<'_>, storage: MirStorageId, into: &mut DenseSet<LoanId>) {
        if let Some(row) = loans.storage_row(storage) {
            self.held.add_row_to(row, into);
        }
    }

    /// Adds what the storage borrowed by each loan in `held` holds, until nothing changes.
    pub(super) fn close_over_referents(&self, loans: &Loans<'_>, held: &mut DenseSet<LoanId>) {
        let mut pending = held.iter().collect::<Vec<_>>();
        let mut reached = DenseSet::empty(loans.len());

        while let Some(loan) = pending.pop() {
            reached.clear();
            self.add_storage_loans(loans, loans.loan(loan).place().storage(), &mut reached);

            for loan in reached.iter().filter(|loan| !held.contains(*loan)).collect::<Vec<_>>() {
                held.insert(loan);
                pending.push(loan);
            }
        }
    }

    /// Returns the mutable loans that code can write through when it gets what holds the loans in `held`.
    pub(super) fn writable(&self, loans: &Loans<'_>, mut held: DenseSet<LoanId>) -> Box<[LoanId]> {
        held = self.mutable(loans, &held);
        self.close_over_referents(loans, &mut held);

        self.mutable(loans, &held).iter().collect()
    }

    fn mutable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        let mut mutable = DenseSet::empty(loans.len());

        for loan in held.iter().filter(|loan| loans.loan(*loan).kind() == BorrowKind::Mutable) {
            mutable.insert(loan);
        }

        mutable
    }

    /// Records what a callee may store behind the mutable borrows it receives, given the loans its arguments hold.
    ///
    /// The callee can move any borrow that it reaches to any such place that can contain one. It can't store a borrow
    /// in what that borrow itself reaches, because the borrow would outlive its own storage.
    fn store_by_callee(&mut self, loans: &Loans<'_>, arguments: &DenseSet<LoanId>) {
        let mut reached = arguments.clone();

        self.close_over_referents(loans, &mut reached);

        let targets = reached
            .iter()
            .map(|loan| loans.loan(loan))
            .filter(|loan| loan.kind() == BorrowKind::Mutable && loan.carries_borrows())
            .map(|loan| loan.place().storage())
            .collect::<BTreeSet<_>>();

        if targets.is_empty() {
            return;
        }

        let mut stored = Vec::new();

        for loan in reached.iter() {
            let mut held = DenseSet::empty(loans.len());

            held.insert(loan);

            let mut behind = held.clone();

            self.close_over_referents(loans, &mut behind);

            let behind = behind
                .iter()
                .map(|loan| loans.loan(loan).place().storage())
                .collect::<BTreeSet<_>>();

            stored.extend(targets.difference(&behind).map(|target| (*target, held.clone())));
        }

        for (target, held) in stored {
            self.hold_in_storage(loans, target, &held);
        }
    }

    /// Adds `held` to what a storage holds, unless its type can't carry a borrow.
    fn hold_in_storage(&mut self, loans: &Loans<'_>, storage: MirStorageId, held: &DenseSet<LoanId>) {
        if let Some(row) = loans.storage_row(storage) {
            self.held.add_to_row(row, held);
        }
    }

    /// Sets what a value holds, unless its type can't carry a borrow.
    fn hold_in_value(&mut self, loans: &Loans<'_>, value: MirValueId, held: &DenseSet<LoanId>) {
        if let Some(row) = loans.value_row(value) {
            self.held.set_row(row, held);
        }
    }

    /// Replaces a storage's whole value.
    ///
    /// Loans through the old value's reference borrow from storage the new value no longer reaches, so they end. A
    /// value that still borrows from that storage also holds the loan the reference came from.
    fn replace(&mut self, loans: &Loans<'_>, storage: MirStorageId, value: &DenseSet<LoanId>) {
        if let Some(row) = loans.storage_row(storage) {
            self.held.set_row(row, value);
        }

        for loan in loans.borrowing(storage) {
            if is_behind_reference(loans.loan(*loan).place().projections()) {
                self.held.remove(*loan);
            }
        }
    }
}

/// The loans of one body and what may hold each of them, at every point of the body.
pub struct BodyLoans<'body> {
    pub(super) loans: Loans<'body>,
    pub(super) held: ForwardResults<LoanState>,
}

impl<'body> BodyLoans<'body> {
    /// Solves the loans of one body. `carries_borrows` says whether a value of a type can contain a borrow.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        values: &SemanticValueStore,
        carries_borrows: &'body dyn Fn(TypeId) -> bool,
    ) -> Self {
        let loans = Loans::new(unit, facts, values, carries_borrows);

        Self {
            held: solve_forward(unit, facts, &LoanAnalysis::new(unit, facts, &loans)),
            loans,
        }
    }
}

/// Tracks which storage and values may hold each loan.
#[derive(Clone, Copy)]
pub struct LoanAnalysis<'body> {
    unit: &'body MirUnit,
    paths: &'body MovePaths,
    loans: &'body Loans<'body>,
}

impl<'body> LoanAnalysis<'body> {
    /// Prepares the analysis of one body.
    pub const fn new(unit: &'body MirUnit, facts: &'body BodyFacts, loans: &'body Loans<'body>) -> Self {
        Self { unit, paths: facts.move_paths(), loans }
    }

    fn none(&self) -> DenseSet<LoanId> {
        DenseSet::empty(self.loans.len())
    }

    /// Adds the loans an operand's value may hold.
    fn add_operand_loans(&self, state: &LoanState, operand: &MirOperand, into: &mut DenseSet<LoanId>) {
        match operand {
            MirOperand::Value(value) => {
                if let Some(row) = self.loans.value_row(*value) {
                    state.held.add_row_to(row, into);
                }
            }
            // A value that can't contain a borrow leaves the borrows around it behind.
            MirOperand::Copy(place) | MirOperand::Move(place)
                if self.loans.can_hold(place.storage(), place.projections()) =>
            {
                self.add_place_loans(state, place, into);
            }
            MirOperand::Copy(_) | MirOperand::Move(_) => {}
            MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {}
        }
    }

    /// Adds the loans that the operands of an operation may hold.
    pub(super) fn add_operation_loans(
        &self,
        state: &LoanState,
        operation: &MirOperationKind,
        into: &mut DenseSet<LoanId>,
    ) {
        operation.for_each_operand(|operand| self.add_operand_loans(state, operand, into));

        // The result that a parent takes over holds what the child got.
        if let MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion {
            completion: Some(storage), ..
        }) = operation
        {
            state.add_storage_loans(self.loans, *storage, into);
        }
    }

    /// Adds the loans a value read from a place may hold.
    ///
    /// A place behind a reference reads the storage the reference's loans borrow, and whatever that storage holds.
    fn add_place_loans(&self, state: &LoanState, place: &MirPlace, into: &mut DenseSet<LoanId>) {
        let (storage, projections) = self.paths.named(place.storage(), place.projections());

        state.add_storage_loans(self.loans, storage, into);

        if is_behind_reference(&projections) {
            state.close_over_referents(self.loans, into);
        }
    }

    /// Records a write of `written` into a place.
    fn write(
        &self,
        state: &mut LoanState,
        storage: MirStorageId,
        projections: &[MirProjection],
        written: &DenseSet<LoanId>,
    ) {
        if is_behind_reference(projections) {
            let mut reached = self.none();

            state.add_storage_loans(self.loans, storage, &mut reached);
            state.close_over_referents(self.loans, &mut reached);
            state.hold_in_storage(self.loans, storage, written);

            for loan in reached.iter() {
                state.hold_in_storage(self.loans, self.loans.loan(loan).place().storage(), written);
            }
        } else if projections.is_empty() {
            state.replace(self.loans, storage, written);
        } else {
            state.hold_in_storage(self.loans, storage, written);
        }
    }

    fn apply_effects(
        &self,
        state: &mut LoanState,
        written: &DenseSet<LoanId>,
        visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        visit(&mut |storage, projections, effect| {
            let can_hold = self.loans.can_hold(storage, projections);

            let (storage, projections) = self.paths.named(storage, projections);

            match effect {
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign if can_hold => {
                    self.write(state, storage, &projections, written);
                }
                MirPlaceEffect::Move | MirPlaceEffect::End if projections.is_empty() => {
                    state.replace(self.loans, storage, &self.none());
                }
                MirPlaceEffect::Initialize
                | MirPlaceEffect::Assign
                | MirPlaceEffect::Read
                | MirPlaceEffect::Move
                | MirPlaceEffect::Borrow(_)
                | MirPlaceEffect::Update
                | MirPlaceEffect::End => {}
            }
        });
    }
}

impl ForwardAnalysis for LoanAnalysis<'_> {
    type State = LoanState;

    fn unreached(&self) -> Self::State {
        LoanState::empty(self.loans)
    }

    fn entry(&self) -> Self::State {
        LoanState::empty(self.loans)
    }

    fn apply_operation(&self, state: &mut Self::State, _: MirOperationId, operation: &MirOperation) {
        let mut incoming = self.none();

        self.add_operation_loans(state, operation.kind(), &mut incoming);

        if let MirOperationKind::Borrow { place, .. } = operation.kind() {
            let result = operation.result().expect("a borrow produces its borrow value");

            // A borrow of a place behind a reference lasts no longer than that reference. Otherwise the new borrow
            // depends on the borrows in its place alone.
            if is_behind_reference(place.projections()) || self.loans.can_hold(place.storage(), place.projections()) {
                self.add_place_loans(state, place, &mut incoming);
            }

            if let Some(loan) = self.loans.created_by(result) {
                incoming.insert(loan);
            }
        }

        self.apply_effects(state, &incoming, |visit| operation.kind().for_each_place_effect(visit));

        match operation.kind() {
            MirOperationKind::Call(_) => state.store_by_callee(self.loans, &incoming),
            // The child writes its result later, from what its frame holds.
            MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame {
                composition: MirFrameComposition::Completion(storage),
                ..
            }) => state.hold_in_storage(self.loans, *storage, &incoming),
            _ => {}
        }

        if let Some(result) = operation.result() {
            state.hold_in_value(self.loans, result, &incoming);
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
                let mut held = self.none();

                self.add_operand_loans(state, argument, &mut held);

                held
            })
            .collect::<Vec<_>>();

        self.apply_effects(state, &self.none(), |visit| successor.for_each_place_effect(visit));

        for (parameter, held) in target.parameters().iter().zip(arguments) {
            state.hold_in_value(self.loans, *parameter, &held);
        }
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        state.held.union_with(&incoming.held)
    }
}

/// Returns whether projections step through a reference.
pub(super) fn is_behind_reference(projections: &[MirProjection]) -> bool {
    projections
        .iter()
        .any(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
}

fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}
