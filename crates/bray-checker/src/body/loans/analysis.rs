use std::collections::BTreeSet;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    ConversionTarget, MirAsyncOperation, MirBlockId, MirCall, MirCallTarget, MirFrameComposition, MirFrameInitializer,
    MirMemoryOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect,
    MirProjection, MirProjectionKind, MirStorageId, MirSuccessor, MirTerminatorKind, MirUnit,
};
use bray_symbols::{BorrowKind, ExecutionProperty, SemanticValueStore, TypeData, TypeId};

use super::super::dataflow::{ForwardAnalysis, ForwardResults, solve_forward};
use super::super::dense::{DenseIndex, DenseSet};
use super::super::facts::BodyFacts;
use super::super::initialization::{InitializationAnalysis, InitializationState};
use super::super::paths::MovePaths;
use super::super::writes::WriteSet;
use super::declared::{BorrowRules, InputBorrows, StoredBorrows};
use super::places::{LoanId, Loans};
use super::rows::built_parts;
use super::state::{HandedOver, Held, HeldValue, LoanState, is_behind_reference, reference_depth};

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

    /// Returns what the body may change, when a clause of its declaration says it.
    pub fn declared_writes(&self) -> Option<&'body WriteSet> {
        self.loans.rules.body.and_then(|declared| declared.writes.as_ref())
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

    /// Returns the loans that a copy of a place may hold.
    fn copy(&self, state: &LoanState, storage: MirStorageId, projections: &[MirProjection]) -> HeldValue {
        let Some(dereference) =
            (projections.iter()).position(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
        else {
            return state.place(self.loans, storage, projections);
        };

        let held = state.reference(self.loans, storage, projections);

        self.copy_from_borrowed(state, &held, &projections[dereference..])
            .unwrap_or_else(|| Held::anywhere(state.reached_through(self.loans, &held)).into())
    }

    /// Returns the loans that a copy of a place behind a reference may hold, when the reference can lead only to places
    /// that the body borrowed itself. `held` is what the reference holds, and `projections` start at the
    /// dereference. A value that the body reads there holds only what the borrowed place holds, not the borrow of it.
    fn copy_from_borrowed(&self, state: &LoanState, held: &Held, projections: &[MirProjection]) -> Option<HeldValue> {
        let (dereference, rest) = projections.split_first().expect("the projections start at a dereference");

        // A reference that holds no loan of the body may lead anywhere.
        held.own.iter().next()?;

        let mut copied = HeldValue::nothing(self.loans);

        for loan in held.own.iter() {
            let loan = self.loans.loan(loan);

            // A borrow of a place behind another reference can outlive what that reference leads to now, and a borrow of
            // a place of another type leads to a part of it or to what lies behind it.
            if loan.is_behind_reference() || loan.place().ty() != dereference.result_type() {
                return None;
            }

            let place = [loan.place().projections(), rest].concat();

            let (storage, place) = self.paths.named(loan.place().storage(), &place);

            copied.add(&self.copy(state, storage, &place));
        }

        Some(copied)
    }

    /// Returns the loans that an operand's value may hold.
    fn operand_value(&self, state: &LoanState, operand: &MirOperand) -> HeldValue {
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
    fn add_operand(&self, state: &LoanState, operand: &MirOperand, into: &mut Held) {
        into.add(&self.operand_value(state, operand).flat());
    }

    /// Returns the loans that the value of an operand may hold itself.
    pub(in crate::body) fn operand(&self, state: &LoanState, operand: &MirOperand) -> DenseSet<LoanId> {
        let mut held = self.nothing();

        self.add_operand(state, operand, &mut held);

        held.own
    }

    /// Returns the loans that code may reach through the references in an operand, without those of the operand itself.
    pub(in crate::body) fn reached_through_operand(&self, state: &LoanState, operand: &MirOperand) -> DenseSet<LoanId> {
        state.reached_through(self.loans, &self.operand_value(state, operand).flat())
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

    /// Returns the borrows of the body that an operation stores outside the body in storage that they reach themselves.
    pub(in crate::body) fn circular(
        &self,
        state: &LoanState,
        id: MirOperationId,
        operation: &MirOperation,
    ) -> DenseSet<LoanId> {
        let mut state = state.with_nothing_circular(self.loans);

        self.apply_operation(&mut state, id, operation);

        state.into_circular()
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

    /// Adds the loans through which code that gets an operand may write. It can't write through a shared borrow unless it
    /// `passes_shared` borrows to change what they reach, but it may through what lies inside the borrowed value.
    pub(in crate::body) fn add_written_loans(
        &self,
        state: &LoanState,
        operand: &MirOperand,
        passes_shared: bool,
        into: &mut DenseSet<LoanId>,
    ) {
        let mut held = self.nothing();

        self.add_operand(state, operand, &mut held);

        let keeps_target = self.unit.operand_type(operand).is_some_and(|ty| {
            matches!(
                self.loans.values.type_data(ty),
                TypeData::Borrow { kind: BorrowKind::Shared, target }
                    if !(passes_shared && (self.loans.rules.changes_shared)(*target))
            )
        });

        if !keeps_target {
            into.union_with(&held.own);
        }

        into.union_with(&held.inside);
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
    fn borrow(&self, state: &LoanState, place: &MirPlace, created: Option<LoanId>) -> Held {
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

        self.loans.narrow_to_part(storage, &projections, &mut held.own);
        self.loans.narrow_to_part(storage, &projections, &mut held.inside);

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

        let inputs = call.arguments().iter().map(|argument| {
            let position = call.input_position(argument);

            let borrows = match (&declared, call.target()) {
                (Some(declared), _) => declared.input(position),
                // These only look at what the caller is about to hand over.
                (None, MirCallTarget::DefaultValue { .. } | MirCallTarget::Predicate(_)) => InputBorrows::Lent {
                    kept: self.default_may_borrow(argument.value(), call.result().ty()),
                    stored: false,
                },
                (None, _) => InputBorrows::Owned,
            };

            let stored = declared
                .as_ref()
                .map_or(StoredBorrows::Kept, |declared| declared.stored(position));

            (argument.value(), borrows, position, stored)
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
        let given = self.hand_over(state, inputs, writes, isolated, Some(operation));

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

    /// Returns whether a default value of type `result` can borrow the storage of an argument that it looks at.
    ///
    /// An argument that is itself a borrow usually hands that borrow on. Only a borrow of the borrow would reach the
    /// argument's storage. For a result that is a borrow, any other argument can lend only the values that it holds as
    /// parts.
    fn default_may_borrow(&self, argument: &MirOperand, result: TypeId) -> bool {
        let argument = self
            .unit
            .operand_type(argument)
            .expect("an argument of a call belongs to its body");

        match self.loans.values.type_data(argument) {
            TypeData::Borrow { target, .. } => (self.loans.rules.default_borrows)(*target, result),
            _ => true,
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
            let inputs =
                memory.operands().iter().zip(0..).map(|(operand, position)| {
                    (operand, declared.input(position), position, declared.stored(position))
                });

            self.hand_over(state, inputs, declared.writes.as_ref(), &declared.isolated, Some(operation))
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

                        (operand, borrows, position, StoredBorrows::Kept)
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
                given.result_leads_to = reached.inside;
            }
        }

        Held { own: given.result, inside: given.result_leads_to }
    }

    /// Records what code that gets these inputs may store, and returns what it got. Each input comes with its position and
    /// whether the result can keep the borrows stored directly in it, and `writes` limits what the code may change. A call
    /// `operation` can keep only parts of an input in its result.
    ///
    /// The code can pass on whatever lies inside its inputs. A borrow that is only lent to it outlives it in other storage
    /// and in the result only when the declaration says so.
    fn hand_over<'operand>(
        &self,
        state: &mut LoanState,
        inputs: impl Iterator<Item = (&'operand MirOperand, InputBorrows, u32, StoredBorrows)>,
        writes: Option<&WriteSet>,
        isolated: &[(u32, Option<u32>)],
        operation: Option<MirOperationId>,
    ) -> Given {
        let mut given = Given {
            arguments: DenseSet::empty(self.loans.len()),
            result_leads_to: DenseSet::empty(self.loans.len()),
            result: DenseSet::empty(self.loans.len()),
        };

        let mut handed = Vec::new();

        for (operand, borrows, position, stored_borrows) in inputs {
            let mut held = self.nothing();

            self.add_operand(state, operand, &mut held);

            let mut passed_on = state.reached_through(self.loans, &held);

            // What the result leads to through this input.
            let leads_to_result = match (borrows, stored_borrows) {
                (_, StoredBorrows::Nothing) => Some(self.nothing().own),
                // What is stored behind a lent borrow or behind a raw pointer in an owned input.
                (_, StoredBorrows::Behind) => self.behind_stored(state, &held),
                _ => None,
            };

            given.result_leads_to.union_with(leads_to_result.as_ref().unwrap_or(&passed_on));

            let mut stored = None;

            match borrows {
                InputBorrows::Owned => {
                    if stored_borrows == StoredBorrows::Kept {
                        given.result.union_with(&held.own);
                    }

                    passed_on.union_with(&held.own);
                }
                InputBorrows::Lent { kept, stored: is_stored } => {
                    let parts = operation.and_then(|operation| self.loans.call_parts(operation, position));

                    match parts {
                        // The result is a borrow of each part that it keeps, made where the call is.
                        Some(parts) if kept => {
                            for part in parts.iter().filter(|part| part.kept) {
                                let part = self.borrow(state, &part.place, part.loan);

                                given.result.union_with(&part.own);
                                given.result_leads_to.union_with(&part.inside);
                            }
                        }
                        _ if kept => {
                            given.result.union_with(&held.own);
                        }
                        _ => {}
                    }

                    // The callee stores the borrow only in what it can change, so the result doesn't get it that way.
                    if is_stored {
                        let mut with_lent = passed_on.clone();

                        with_lent.union_with(&held.own);
                        stored = Some(with_lent);
                    }
                }
            }

            let own = held.own.clone();
            let mut leads_to = held.own;

            leads_to.union_with(&held.inside);
            given.arguments.union_with(&leads_to);

            let ty = self.unit.operand_type(operand).expect("an input of a call belongs to its body");
            let BorrowRules { stores_named, leads_to_borrows, .. } = self.loans.rules;

            // A call stores what lies inside its inputs only in the storage that it can change. When the declaration
            // names parts of this input, those are all it can change.
            let written_parts = operation
                .and_then(|operation| self.loans.call_parts(operation, position))
                .map(|parts| parts.iter().filter(|part| part.written).collect::<Vec<_>>())
                .filter(|written| !written.is_empty());

            handed.push(HandedOver {
                position,
                own,
                leads_to,
                passed_on: stored.unwrap_or(passed_on),
                // Code that gets `&mut [u64]` can only store numbers, whatever the value around them holds.
                is_changed: leads_to_borrows(ty) && writes.is_none_or(|writes| writes.includes(position)),
                stores_named: match written_parts {
                    Some(written) => written.iter().any(|part| stores_named(part.place.ty())),
                    None => stores_named(ty),
                },
            });
        }

        state.store_by_callee(self.loans, &handed, isolated);
        given.result.union_with(&given.result_leads_to);

        given
    }

    /// Returns what the borrows stored in what a lent input's borrow reaches lead to, without those borrows, when the
    /// borrow can lead only to places that the body borrowed itself.
    fn behind_stored(&self, state: &LoanState, held: &Held) -> Option<DenseSet<LoanId>> {
        // A reference that holds no loan of the body may lead anywhere.
        held.own.iter().next()?;

        let mut behind = DenseSet::empty(self.loans.len());

        for loan in held.own.iter() {
            if self.loans.loan(loan).is_behind_reference() {
                return None;
            }

            let target = state.borrowed(self.loans, loan);

            behind.union_with(&state.reached_through(self.loans, &target));
        }

        Some(behind)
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
                | MirPlaceEffect::Move
                | MirPlaceEffect::Borrow(_)
                | MirPlaceEffect::Update
                | MirPlaceEffect::End => {}
            }
        });
    }
}

/// The loans that other code gets from the body.
struct Given {
    /// The loans that the inputs hold.
    arguments: DenseSet<LoanId>,
    /// The loans that the result may lead to.
    result_leads_to: DenseSet<LoanId>,
    /// The loans that its result may hold.
    result: DenseSet<LoanId>,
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
