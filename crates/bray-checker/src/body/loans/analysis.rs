use std::collections::BTreeSet;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    ConversionTarget, MirAsyncOperation, MirBlockId, MirCall, MirCallTarget, MirFrameComposition, MirFrameInitializer,
    MirMemoryOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect,
    MirProjection, MirProjectionKind, MirStorageId, MirSuccessor, MirTerminatorKind, MirUnit, MirValue,
};
use bray_symbols::{ExecutionProperty, SemanticValueStore, TypeData};

use super::super::dataflow::{ForwardAnalysis, ForwardResults, solve_forward};
use super::super::dense::{DenseIndex, DenseSet};
use super::super::facts::BodyFacts;
use super::super::initialization::{InitializationAnalysis, InitializationState};
use super::super::paths::MovePaths;
use super::super::terms::evaluates_default;
use super::super::writes::WriteSet;
use super::declared::{BorrowRules, EndChanges, InputBorrows, StoredBorrows};
use super::handed::HandedInput;
use super::held::{Held, HeldValue};
use super::model::LoanId;
use super::places::Loans;
use super::rows::built_parts;
use super::state::{LoanState, UnseenStores, is_behind_reference, reference_depth};

/// The loans of one body and what may hold each of them, at every point of the body.
pub struct BodyLoans<'body> {
    pub(in crate::body) loans: Loans<'body>,
    pub(in crate::body) held: ForwardResults<LoanState>,
    /// Which storage holds a value at every point of the body. The end of a value that isn't there runs no code.
    pub(in crate::body) initialized: ForwardResults<InitializationState>,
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
            initialized: solve_forward(unit, facts, &InitializationAnalysis::new(unit, facts)),
            loans,
        }
    }

    /// Returns the parts below borrowed places that writes through shared borrows can change. The body doesn't name them
    /// itself.
    pub fn shared_change_parts(&self) -> BTreeSet<StorageProjection> {
        (0..self.loans.loans.len())
            .filter_map(|index| self.loans.shared_changes(LoanId::from_index(index)).1)
            .flat_map(|paths| paths.iter().flat_map(|path| path.iter().copied()).collect::<Vec<_>>())
            .collect()
    }

    /// Returns whether the body's declaration has an `isolated(...)` postcondition.
    pub fn states_isolation(&self) -> bool {
        self.loans.rules.body.is_some_and(|declared| !declared.isolated.is_empty())
    }

    /// Returns what the body may change, when a clause of its declaration says it.
    pub fn declared_writes(&self) -> Option<&'body WriteSet> {
        self.loans.rules.body.and_then(|declared| declared.writes.as_ref())
    }
}

/// Tracks which storage and values may hold each loan.
#[derive(Clone, Copy)]
pub struct LoanAnalysis<'body> {
    pub(super) unit: &'body MirUnit,
    paths: &'body MovePaths,
    pub(super) loans: &'body Loans<'body>,
}

impl<'body> LoanAnalysis<'body> {
    /// Prepares the analysis of one body.
    pub const fn new(unit: &'body MirUnit, facts: &'body BodyFacts, loans: &'body Loans<'body>) -> Self {
        Self { unit, paths: facts.move_paths(), loans }
    }

    pub(super) fn nothing(&self) -> Held {
        Held::nothing(self.loans)
    }

    /// Returns the loans that a copy of a place may hold.
    pub(super) fn copy(&self, state: &LoanState, storage: MirStorageId, projections: &[MirProjection]) -> HeldValue {
        let Some(dereference) =
            (projections.iter()).position(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
        else {
            return state.place(self.loans, storage, projections);
        };

        let mut copied = self.copy_behind(
            state,
            &state.reference(self.loans, storage, projections),
            &projections[dereference..],
        );

        copied.change_sets(&mut |held| self.loans.narrow_to_reference(storage, projections, held));

        copied
    }

    /// Returns the loans that a copy of a place behind a reference may hold. `held` is what the reference holds, and
    /// `projections` start at the dereference.
    fn copy_behind(&self, state: &LoanState, held: &Held, projections: &[MirProjection]) -> HeldValue {
        self.copy_from_borrowed(state, held, projections)
            .unwrap_or_else(|| Held::anywhere(state.reached_through(self.loans, held)).into())
    }

    /// Returns the loans that a copy of a place behind a reference may hold, when the reference can lead only to places
    /// that the body borrowed itself. `held` is what the reference holds, and `projections` start at the
    /// dereference. A value that the body reads there holds only what the borrowed place holds, not the borrow of it.
    fn copy_from_borrowed(&self, state: &LoanState, held: &Held, projections: &[MirProjection]) -> Option<HeldValue> {
        let (dereference, rest) = projections.split_first().expect("the projections start at a dereference");

        // A reference that holds no loan of the body may lead anywhere.
        held.own.iter().next()?;

        let mut copied = HeldValue::nothing(self.loans);

        for id in held.own.iter() {
            let loan = self.loans.loan(id);

            // A borrow of a place behind another reference can outlive what that reference leads to now, and a borrow of
            // a place of another type leads to a part of it or to what lies behind it.
            if loan.is_behind_reference() || loan.place().ty() != dereference.result_type() {
                return None;
            }

            // The reference may lead to any element of an array that the body borrowed one of.
            if self.loans.first_element(id).is_some() {
                let held = state.borrowed(self.loans, id);

                let dereference = rest
                    .iter()
                    .position(|projection| matches!(projection.kind(), MirProjectionKind::Dereference));

                copied.add(&match dereference {
                    Some(dereference) => self.copy_behind(state, &held, &rest[dereference..]),
                    None => held.into(),
                });

                continue;
            }

            let place = [loan.place().projections(), rest].concat();

            let (storage, place) = self.paths.named(loan.place().storage(), &place);

            copied.add(&self.copy(state, storage, &place));
        }

        Some(copied)
    }

    /// Returns the loans that an operand's value may hold.
    pub(super) fn operand_value(&self, state: &LoanState, operand: &MirOperand) -> HeldValue {
        match operand {
            MirOperand::Value(value) => self
                .loans
                .rows
                .value(*value)
                .map_or_else(|| HeldValue::nothing(self.loans), |row| state.value(self.loans, row)),
            // A value that can't contain a borrow leaves the borrows around it behind.
            MirOperand::Copy(place) | MirOperand::Move(place)
                if self.loans.can_hold(place.storage(), place.projections()) =>
            {
                let (storage, projections) = self.paths.named(place.storage(), place.projections());

                self.copy(state, storage, &projections)
            }
            MirOperand::Copy(_)
            | MirOperand::Move(_)
            | MirOperand::Constant { .. }
            | MirOperand::ConstantTerm { .. }
            | MirOperand::Immediate { .. } => HeldValue::nothing(self.loans),
        }
    }

    /// Adds the loans an operand's value may hold.
    pub(super) fn add_operand(&self, state: &LoanState, operand: &MirOperand, into: &mut Held) {
        into.add(&self.operand_value(state, operand).flat());
    }

    /// Returns the loans that the value of an operand may hold itself.
    pub(in crate::body) fn operand(&self, state: &LoanState, operand: &MirOperand) -> DenseSet<LoanId> {
        let mut held = self.nothing();

        self.add_operand(state, operand, &mut held);

        held.own
    }

    /// Returns the loans that the references in an operand may lead to, as far as the operand itself tells.
    pub(in crate::body) fn behind_operand(&self, state: &LoanState, operand: &MirOperand) -> DenseSet<LoanId> {
        self.operand_value(state, operand).flat().inside
    }

    /// Returns the loans that code may reach through the references in an operand, without those of the operand itself.
    pub(in crate::body) fn reached_through_operand(&self, state: &LoanState, operand: &MirOperand) -> DenseSet<LoanId> {
        self.reached_through_value(state, operand, &self.operand_value(state, operand).flat())
    }

    /// Returns the loans that code may reach through the references in an operand that holds `held`. A borrow of a value
    /// that can't hold a borrow leads to none, also when the value lies in one that holds borrows.
    pub(super) fn reached_through_value(
        &self,
        state: &LoanState,
        operand: &MirOperand,
        held: &Held,
    ) -> DenseSet<LoanId> {
        if self.leads_further(operand) {
            state.reached_through(self.loans, held)
        } else {
            self.nothing().own
        }
    }

    /// Returns whether the references in an operand can lead to a borrow. A constant holds none of the body.
    pub(super) fn leads_further(&self, operand: &MirOperand) -> bool {
        let ty = match operand {
            MirOperand::Value(value) => (self.unit.value(*value)).expect("an operand belongs to its body").ty(),
            MirOperand::Copy(place) | MirOperand::Move(place) => place.ty(),
            MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {
                return false;
            }
        };

        !matches!(self.loans.values.type_data(ty), TypeData::Borrow { target, .. } if !self.loans.carries_borrows(*target))
    }

    /// Returns the loans that code may reach when it gets the value in a place.
    pub(in crate::body) fn reached_from_place(
        &self,
        state: &LoanState,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> DenseSet<LoanId> {
        if !self.loans.can_hold(storage, projections) {
            return self.nothing().own;
        }

        let (storage, projections) = self.paths.named(storage, projections);

        let held = self.copy(state, storage, &projections).flat();
        let mut reached = state.reached_through(self.loans, &held);

        reached.union_with(&held.own);

        reached
    }

    /// Returns the loans that an operation itself may store in storage of a caller or of the program.
    pub(in crate::body) fn stores_outside(
        &self,
        state: &LoanState,
        id: MirOperationId,
        operation: &MirOperation,
    ) -> DenseSet<LoanId> {
        let mut state = state.with_nothing_outside();

        self.apply_operation(&mut state, id, operation);

        state.stored_outside().clone()
    }

    /// Returns the borrows that an operation stores in storage that they reach themselves, or where the callers of the
    /// body can't see it.
    pub(in crate::body) fn unseen_stores(
        &self,
        state: &LoanState,
        id: MirOperationId,
        operation: &MirOperation,
    ) -> UnseenStores {
        let mut state = state.with_nothing_unseen(self.loans);

        self.apply_operation(&mut state, id, operation);

        state.into_unseen()
    }

    /// Returns the state after an operation.
    pub(in crate::body) fn after(&self, state: &LoanState, id: MirOperationId, operation: &MirOperation) -> LoanState {
        let mut state = state.clone();

        self.apply_operation(&mut state, id, operation);

        state
    }

    /// Adds the loans that an operand may hold.
    pub(in crate::body) fn add_operand_loans(
        &self,
        state: &LoanState,
        operand: &MirOperand,
        into: &mut DenseSet<LoanId>,
    ) {
        let mut held = self.nothing();

        self.add_operand(state, operand, &mut held);

        into.union_with(&held.own);
        into.union_with(&held.inside);
    }

    /// Adds the loans through which code that gets an operand may write, as `Held::add_written` does.
    pub(in crate::body) fn add_written_loans(
        &self,
        state: &LoanState,
        operand: &MirOperand,
        passes_shared: bool,
        into: &mut DenseSet<LoanId>,
    ) {
        let mut held = self.nothing();

        self.add_operand(state, operand, &mut held);

        held.add_written(self.loans, self.unit.operand_type(operand), passes_shared, into);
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

    /// Returns the loans that the result of an operation that only moves or combines values may hold.
    fn combined(&self, state: &LoanState, operation: &MirOperationKind) -> HeldValue {
        match operation {
            MirOperationKind::Store { value, .. } => return self.operand_value(state, value),
            MirOperationKind::Convert { operand, conversion } if *conversion.target() == ConversionTarget::Identity => {
                return self.operand_value(state, operand);
            }
            _ => {}
        }

        let Some(parts) = built_parts(operation) else {
            return self.operands(state, operation).into();
        };

        HeldValue {
            anywhere: self.nothing(),
            parts: parts
                .into_iter()
                .map(|(part, operand)| (part, self.operand_value(state, operand)))
                .collect(),
        }
    }

    /// Returns the loans that a new borrow of a place may hold.
    pub(super) fn borrow(&self, state: &LoanState, place: &MirPlace, created: Option<LoanId>) -> Held {
        let (storage, projections) = self.paths.named(place.storage(), place.projections());

        let mut held = self.nothing();

        // A borrow of a place behind a reference lasts no longer than that reference. What another borrowed place holds
        // stays in that place, where the new borrow leads to it.
        if let Some(reference) = self.loans.last_shared_reference(&projections) {
            // A shared reference is copied freely, so nothing on the way to it limits what lies behind it.
            let (before, after) = projections.split_at(reference);

            held = self.copy(state, storage, before).flat();

            if reference_depth(after) > 1 {
                held.add(&Held::anywhere(state.reached_through(self.loans, &held)));
            }
        } else if is_behind_reference(&projections) {
            held = state.reference(self.loans, storage, &projections);

            if reference_depth(&projections) > 1 {
                held.add(&Held::anywhere(state.reached_through(self.loans, &held)));
            }
        } else if created.is_none() && self.loans.can_hold(place.storage(), place.projections()) {
            held = state.place(self.loans, storage, &projections).flat();
        }

        for held in [&mut held.own, &mut held.inside] {
            self.loans.narrow_to_part(storage, &projections, held);
            self.loans.narrow_to_reference(storage, &projections, held);
        }

        if let Some(loan) = created {
            held.own.insert(loan);
        }

        held
    }

    /// Adds the loans through which a call operation changes what it gets through the input at a position, when its
    /// declaration names parts of the input. They are borrows of the parts that it changes, made where the call is.
    ///
    /// Returns false when the declaration names no parts of the input.
    pub(in crate::body) fn add_written_parts(
        &self,
        state: &LoanState,
        operation: MirOperationId,
        position: u32,
        into: &mut DenseSet<LoanId>,
    ) -> bool {
        let Some(parts) = self.loans.call_parts(operation, position) else {
            return false;
        };

        for part in parts.iter().filter(|part| part.written) {
            let part = self.borrow(state, &part.place, part.loan);

            into.union_with(&part.own);
            into.union_with(&part.inside);
        }

        true
    }

    /// Records what a call may store, and returns the loans that its result may hold.
    fn call(
        &self,
        state: &mut LoanState,
        operation: MirOperationId,
        kind: &MirOperationKind,
        call: &MirCall,
        is_async: bool,
    ) -> Held {
        let declared = (self.loans.rules.declared)(kind);
        let facts = self.loans.rules.defaults.get(&operation);

        let inputs = call.arguments().iter().map(|argument| {
            let position = call.input_position(argument);

            let (borrows, stored) = match (&declared, call.target()) {
                (Some(declared), _) => (declared.input(position), declared.stored(position)),
                // A default value only looks at what the caller is about to hand over.
                (None, _) if facts.is_some() || evaluates_default(kind) => {
                    let stored = if facts.is_none_or(|facts| facts.hands_on(position)) {
                        StoredBorrows::Kept
                    } else {
                        StoredBorrows::Nothing
                    };

                    let kept = facts.is_none_or(|facts| facts.lends(position));

                    (InputBorrows::Lent { kept, stored: false }, stored)
                }
                (None, MirCallTarget::Predicate(_)) => {
                    (InputBorrows::Lent { kept: false, stored: false }, StoredBorrows::Nothing)
                }
                (None, _) => (InputBorrows::Owned, StoredBorrows::Kept),
            };

            HandedInput {
                operand: argument.value(),
                position,
                borrows,
                stored,
                leads_to_lent: declared.as_ref().is_none_or(|declared| declared.leads_to_lent(position)),
                leads_to_stored: declared.as_ref().is_none_or(|declared| declared.leads_to_stored(position)),
                stores_behind: declared.as_ref().is_none_or(|declared| declared.stores_behind(position)),
            }
        });

        // A pure call changes nothing that its caller can reach, so it stores no borrow there.
        let nothing = WriteSet::nothing();

        let is_pure = call
            .phase_behaviors()
            .is_some_and(|behaviors| behaviors.body().promises(ExecutionProperty::Pure));

        let writes = if is_pure {
            Some(&nothing)
        } else {
            declared.as_ref().and_then(|declared| declared.writes.as_ref())
        };

        let isolated = declared.as_ref().map_or(&[][..], |declared| &declared.isolated);
        let mut given = self.hand_over(state, inputs, writes, isolated, Some(operation));

        self.add_statics(state, operation, &mut given);

        if is_async {
            // The frame keeps every argument until the child completes.
            let mut own = given.arguments;

            own.union_with(&given.result);

            return Held { own, inside: given.result };
        }

        let completes_later = declared.as_ref().is_some_and(|declared| declared.completes_later);

        Held {
            inside: if completes_later {
                given.result.clone()
            } else {
                given.result_leads_to
            },
            own: given.result,
        }
    }

    /// Records what a memory operation may store, and returns the loans that its result may hold.
    fn memory(
        &self,
        state: &mut LoanState,
        operation: MirOperationId,
        kind: &MirOperationKind,
        memory: &MirMemoryOperation,
    ) -> Held {
        // An operation that replaces a call keeps what the declaration of the callable says.
        let mut given = if let Some(declared) = (self.loans.rules.declared)(kind) {
            let inputs = memory.operands().iter().zip(0..).map(|(operand, position)| HandedInput {
                operand,
                position,
                borrows: declared.input(position),
                stored: declared.stored(position),
                leads_to_lent: declared.leads_to_lent(position),
                leads_to_stored: declared.leads_to_stored(position),
                stores_behind: declared.stores_behind(position),
            });

            let mut given =
                self.hand_over(state, inputs, declared.writes.as_ref(), &declared.isolated, Some(operation));

            self.add_statics(state, operation, &mut given);

            given
        } else {
            let kind = memory.kind();

            let inputs =
                memory
                    .operands()
                    .iter()
                    .zip(memory.operand_types())
                    .zip(0..)
                    .map(|((operand, ty), position)| {
                        let index = usize::try_from(position).expect("an operand index fits");

                        let is_lent = !kind.takes_value(index)
                            && matches!(self.loans.values.type_data(*ty), TypeData::Borrow { .. });

                        let borrows = if is_lent {
                            InputBorrows::Lent { kept: kind.returns_borrow(), stored: false }
                        } else {
                            InputBorrows::Owned
                        };

                        HandedInput {
                            operand,
                            position,
                            borrows,
                            stored: StoredBorrows::Kept,
                            leads_to_lent: false,
                            // An operation puts no operand into other storage that its result leads to.
                            leads_to_stored: is_lent,
                            stores_behind: true,
                        }
                    });

            self.hand_over(state, inputs, None, &[], None)
        };

        // A borrow anchored to an owner or capability depends on its root, but reaches only what its pointer addresses.
        if matches!(
            memory.kind(),
            CheckedMemoryOperationKind::BorrowFrom { .. } | CheckedMemoryOperationKind::BorrowRangeFrom { .. }
        ) {
            self.loans.anchor_to_parts(&mut given.result);

            if self.loans.leaves_out_pointers() {
                let [_, pointer, ..] = memory.operands() else {
                    panic!("a borrow of a raw place has a root and a pointer: {memory:?}");
                };

                let mut reached = self.nothing();

                self.add_operand(state, pointer, &mut reached);
                given.result.intersect_with(&self.loans.vouched);
                given.result_leads_to = reached.behind_pointer();
            }
        }

        Held { own: given.result, inside: given.result_leads_to }
    }

    /// Records what the destructor of a value that ends may store. It gets the value like a callee does. The body can put a
    /// borrow into a value of a type that it doesn't know only through a trait, so the end of such a value stores nothing.
    fn end_value(&self, state: &mut LoanState, place: &MirPlace) {
        let rules = &self.loans.rules;

        if (rules.end_changes)(place.ty()) != EndChanges::Anything || !(rules.stores_known)(place.ty()) {
            return;
        }

        let value = MirOperand::Move(place.clone());

        let input = HandedInput {
            operand: &value,
            position: 0,
            borrows: InputBorrows::Owned,
            stored: StoredBorrows::Nothing,
            leads_to_lent: false,
            leads_to_stored: false,
            stores_behind: true,
        };

        self.hand_over(state, [input].into_iter(), None, &[], None);
    }

    fn apply_effects(
        &self,
        state: &mut LoanState,
        written: &HeldValue,
        visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        visit(&mut |storage, projections, effect| {
            let can_hold = self.loans.can_hold(storage, projections);

            let (storage, projections) = self.paths.named(storage, projections);

            match effect {
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign if can_hold => {
                    if is_behind_reference(&projections) {
                        state.write_behind(self.loans, storage, &projections, &written.clone().flat());
                    } else {
                        state.write_place(self.loans, storage, &projections, written);
                    }
                }
                MirPlaceEffect::Move | MirPlaceEffect::End if !is_behind_reference(&projections) => {
                    state.write_place(self.loans, storage, &projections, &HeldValue::nothing(self.loans));
                }
                MirPlaceEffect::Initialize
                | MirPlaceEffect::Assign
                | MirPlaceEffect::Read
                | MirPlaceEffect::Measure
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
        LoanState::entry(self.loans)
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation) {
        let incoming = match operation.kind() {
            MirOperationKind::Borrow { place, .. } => {
                let result = operation.result().expect("a borrow produces its borrow value");

                self.borrow(state, place, self.loans.created_by(result)).into()
            }
            kind @ MirOperationKind::Call(call) => self.call(state, id, kind, call, false).into(),
            kind @ MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => self.call(state, id, kind, call, true).into(),
            kind @ MirOperationKind::Memory(memory) => self.memory(state, id, kind, memory).into(),
            operation => self.combined(state, operation),
        };

        state.split.union_with(&incoming.repeated(self.loans));

        if let Some(place) = operation.kind().ended_place() {
            self.end_value(state, place);
        }

        self.apply_effects(state, &incoming, |visit| operation.kind().for_each_place_effect(visit));

        // The child writes its result later.
        if let MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame {
            composition: MirFrameComposition::Completion(storage),
            ..
        }) = operation.kind()
        {
            let completion = Held::anywhere(incoming.clone().flat().inside);

            state.hold_in_place(self.loans, *storage, &[], false, &completion);
        }

        if let Some(result) = operation.result() {
            // Other code can borrow parts of what it gets. A memory operation only moves values.
            let is_from_elsewhere = matches!(operation.kind(), MirOperationKind::Call(_) | MirOperationKind::Async(_));

            let holds_several = |value: &MirValue| (self.loans.rules.holds_several)(value.ty());

            if is_from_elsewhere && self.unit.value(result).is_some_and(holds_several) {
                state.split.union_with(&incoming.anywhere.own);
            }

            state.set_value(self.loans, self.loans.rows.value(result), &incoming);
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
            .map(|argument| self.operand_value(state, argument))
            .collect::<Vec<_>>();

        self.apply_effects(state, &HeldValue::nothing(self.loans), |visit| {
            successor.for_each_place_effect(visit)
        });

        for (parameter, held) in target.parameters().iter().zip(arguments) {
            state.set_value(self.loans, self.loans.rows.value(*parameter), &held);
        }
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        state.union_with(incoming)
    }
}
