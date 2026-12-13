use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirFrameComposition, MirFrameInitializer, MirOperand, MirOperation,
    MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection, MirStorageId, MirSuccessor,
    MirTerminatorKind, MirUnit,
};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};

use super::super::dataflow::{ForwardAnalysis, ForwardResults, solve_forward};
use super::super::dense::DenseSet;
use super::super::facts::BodyFacts;
use super::super::paths::MovePaths;
use super::declared::{BorrowRules, InputBorrows};
use super::places::{LoanId, Loans};
use super::state::{Held, LoanState, is_behind_reference, reference_depth};

/// The loans of one body and what may hold each of them, at every point of the body.
pub struct BodyLoans<'body> {
    pub(in crate::body) loans: Loans<'body>,
    pub(in crate::body) held: ForwardResults<LoanState>,
}

impl<'body> BodyLoans<'body> {
    /// Solves the loans of one body.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        values: &'body SemanticValueStore,
        rules: BorrowRules<'body>,
    ) -> Self {
        let loans = Loans::new(unit, facts, values, rules);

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

    fn nothing(&self) -> Held {
        Held::nothing(self.loans)
    }

    /// Adds the loans an operand's value may hold.
    fn add_operand(&self, state: &LoanState, operand: &MirOperand, into: &mut Held) {
        match operand {
            MirOperand::Value(value) => state.add_row_to(self.loans, self.loans.value_row(*value), into),
            // A value that can't contain a borrow leaves the borrows around it behind.
            MirOperand::Copy(place) | MirOperand::Move(place)
                if self.loans.can_hold(place.storage(), place.projections()) =>
            {
                let (storage, projections) = self.paths.named(place.storage(), place.projections());

                let held = state.storage(self.loans, storage);

                if is_behind_reference(&projections) {
                    into.add(&Held::anywhere(state.reached_through(self.loans, &held)));

                    // A mutable borrow taken from behind a reference gives its exclusive access back to that
                    // reference.
                    if matches!(
                        self.loans.values.type_data(place.ty()),
                        TypeData::Borrow { kind: BorrowKind::Mutable, .. }
                    ) {
                        into.own.union_with(&held.own);
                    }
                } else {
                    into.add(&held);
                }
            }
            MirOperand::Copy(_) | MirOperand::Move(_) => {}
            MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {}
        }
    }

    /// Adds the loans that the operands of an operation may hold.
    pub(in crate::body) fn add_operation_loans(
        &self,
        state: &LoanState,
        operation: &MirOperationKind,
        into: &mut DenseSet<LoanId>,
    ) {
        let held = self.operands(state, operation);

        into.union_with(&held.own);
        into.union_with(&held.inside);
    }

    /// Returns the loans that the operands of an operation may hold.
    fn operands(&self, state: &LoanState, operation: &MirOperationKind) -> Held {
        let mut held = self.nothing();

        operation.for_each_operand(|operand| self.add_operand(state, operand, &mut held));

        // The result that a parent takes over holds what the child got.
        if let MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion {
            completion: Some(storage), ..
        }) = operation
        {
            held.add(&state.storage(self.loans, *storage));
        }

        held
    }

    /// Returns the loans that a new borrow of a place may hold.
    fn borrow(&self, state: &LoanState, place: &MirPlace, created: Option<LoanId>) -> Held {
        let (storage, projections) = self.paths.named(place.storage(), place.projections());

        let mut held = self.nothing();

        // A borrow of a place behind a reference lasts no longer than that reference. What another borrowed place holds
        // stays in that place, where the new borrow leads to it.
        if is_behind_reference(&projections) {
            held = state.storage(self.loans, storage);

            if reference_depth(&projections) > 1 {
                held.add(&Held::anywhere(state.reached_through(self.loans, &held)));
            }
        } else if created.is_none() && self.loans.can_hold(place.storage(), place.projections()) {
            held = state.storage(self.loans, storage);
        }

        if let Some(loan) = created {
            held.own.insert(loan);
        }

        held
    }

    /// Records what a call may store, and returns the loans that its result may hold.
    ///
    /// The callee can pass on whatever lies inside its arguments. A borrow that the call lends never outlives the call
    /// in other storage, and the result holds it only when the declaration says so.
    fn call(&self, state: &mut LoanState, call: &MirCall, is_async: bool) -> Held {
        let declared = (self.loans.rules.declared)(call);
        let mut arguments = DenseSet::empty(self.loans.len());
        let mut passed_on = DenseSet::empty(self.loans.len());
        let mut kept = DenseSet::empty(self.loans.len());

        for argument in call.arguments() {
            let mut held = self.nothing();

            self.add_operand(state, argument.value(), &mut held);

            passed_on.union_with(&state.reached_through(self.loans, &held));

            match declared.as_ref().map_or(InputBorrows::Owned, |declared| declared.of(argument)) {
                InputBorrows::Owned => {
                    passed_on.union_with(&held.own);
                }
                InputBorrows::Lent { kept: true } => {
                    kept.union_with(&held.own);
                }
                InputBorrows::Lent { kept: false } => {}
            }

            arguments.union_with(&held.own);
            arguments.union_with(&held.inside);
        }

        state.store_by_callee(self.loans, &arguments, &passed_on);

        let mut own = passed_on.clone();

        own.union_with(&kept);

        if is_async {
            // The frame keeps every argument until the child completes.
            let completion = own;

            arguments.union_with(&completion);

            return Held { own: arguments, inside: completion };
        }

        let mut inside = passed_on;

        if declared.is_some_and(|declared| declared.completes_later) {
            inside.union_with(&kept);
        }

        Held { own, inside }
    }

    /// Records a write of `written` into a place.
    fn write(&self, state: &mut LoanState, storage: MirStorageId, projections: &[MirProjection], written: &Held) {
        if is_behind_reference(projections) {
            let mut reached = DenseSet::empty(self.loans.len());

            state.add_storage_loans(self.loans, storage, &mut reached);
            state.close_over_referents(self.loans, &mut reached);
            state.hold_in_place(self.loans, storage, true, written);

            for loan in reached.iter() {
                let place = self.loans.loan(loan).place();

                state.hold_in_place(self.loans, place.storage(), is_behind_reference(place.projections()), written);
            }
        } else if projections.is_empty() {
            state.replace(self.loans, storage, written);
        } else {
            state.hold_in_place(self.loans, storage, false, written);
        }
    }

    fn apply_effects(
        &self,
        state: &mut LoanState,
        written: &Held,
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
                    state.replace(self.loans, storage, &self.nothing());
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
        let incoming = match operation.kind() {
            MirOperationKind::Borrow { place, .. } => {
                let result = operation.result().expect("a borrow produces its borrow value");

                self.borrow(state, place, self.loans.created_by(result))
            }
            MirOperationKind::Call(call) => self.call(state, call, false),
            MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => self.call(state, call, true),
            operation => self.operands(state, operation),
        };

        self.apply_effects(state, &incoming, |visit| operation.kind().for_each_place_effect(visit));

        // The child writes its result later.
        if let MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame {
            composition: MirFrameComposition::Completion(storage),
            ..
        }) = operation.kind()
        {
            let completion = Held::anywhere(incoming.inside.clone());

            state.hold_in_place(self.loans, *storage, false, &completion);
        }

        if let Some(result) = operation.result() {
            state.set_row(self.loans, self.loans.value_row(result), &incoming);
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
                let mut held = self.nothing();

                self.add_operand(state, argument, &mut held);

                held
            })
            .collect::<Vec<_>>();

        self.apply_effects(state, &self.nothing(), |visit| successor.for_each_place_effect(visit));

        for (parameter, held) in target.parameters().iter().zip(arguments) {
            state.set_row(self.loans, self.loans.value_row(*parameter), &held);
        }
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        let own = state.own.union_with(&incoming.own);

        state.inside.union_with(&incoming.inside) || own
    }
}
