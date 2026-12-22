//! What the compiler can't evaluate.

use std::collections::BTreeSet;

use bray_bound_tree::BoundCallResult;
use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirCallTarget, MirOperand, MirOperation, MirOperationId, MirOperationKind,
    MirPanicCause, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirStorageKind, MirTerminatorKind,
    MirUnitKey, MirValueOrigin,
};
use bray_symbols::BorrowKind;

use super::model::{Breach, Excuse, PromisedEffect};
use super::reach::terminator;
use super::scan::PromiseScan;
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseSet;
use crate::body::loans::{LoanAnalysis, LoanState, is_behind_reference};
use crate::body::terms::{calls_constant, is_constant_callable, stops_the_body};

impl PromiseScan<'_> {
    /// Finds what the compiler can't evaluate. A body that also promises to end normally breaks that promise when it
    /// panics or never ends, so those aren't found here.
    pub(super) fn constant(&self, ends_normally: bool, found: &mut Vec<Breach>) {
        let blocks = self.reached_blocks(&PromisedEffect::Constant);

        let mut add = |location, excuse| {
            let cause = match excuse {
                Excuse::Ends(_) => Cause::UnboundedLoop,
                _ => Cause::Unproven,
            };

            found.push(Breach {
                location,
                effect: PromisedEffect::Constant,
                cause,
                excuse,
            });
        };

        for block in &blocks {
            let data = self.unit.block(*block).expect("a reached block belongs to its body");

            for id in data.operations() {
                let kind = self.unit.operation(*id).expect("a block lists operations of its body").kind();

                if !self.is_evaluated(*id, kind) {
                    add(BodyLocation::Operation(*id), Excuse::Unreached);
                }
            }

            let kind = data.terminator().kind();

            let stops = match kind {
                // Nothing catches a panic while the compiler evaluates a body. The evaluation of a constant reports the
                // panic that it reaches.
                MirTerminatorKind::Panic { report, .. } => {
                    !self.panic_escapes(*block)
                        || !ends_normally && !self.initializes_constant() && !self.reports_assertion(report)
                }
                kind => stops_the_body(kind),
            };

            if stops {
                add(BodyLocation::Terminator(*block), Excuse::Unreached);
            }
        }

        for location in self.unevaluated_accesses(&blocks) {
            add(location, Excuse::Unreached);
        }

        if ends_normally {
            return;
        }

        for cycle in self.unbounded_cycles(&blocks) {
            let start = self.facts.first(cycle.keys().copied());

            add(BodyLocation::Terminator(start), Excuse::Ends(cycle));
        }
    }

    /// Whether a panic reports an assertion that doesn't hold.
    fn reports_assertion(&self, report: &MirOperand) -> bool {
        match report {
            MirOperand::Value(value) => {
                let value = self.unit.value(*value).expect("a report is a value of its body");

                let MirValueOrigin::Operation(operation) = value.origin() else {
                    return false;
                };

                matches!(
                    self.unit.operation(operation).map(MirOperation::kind),
                    Some(MirOperationKind::PanicReport(MirPanicCause::Assertion(_)))
                )
            }
            // The report waits there while the panic releases what the body still owns.
            MirOperand::Copy(place) | MirOperand::Move(place) => {
                let mut stored = self
                    .unit
                    .operations()
                    .iter()
                    .filter_map(|operation| match operation.kind() {
                        MirOperationKind::Store { destination, value, .. }
                            if destination.storage() == place.storage() =>
                        {
                            Some(value)
                        }
                        _ => None,
                    })
                    .peekable();

                stored.peek().is_some()
                    && stored.all(|value| matches!(value, MirOperand::Value(_)) && self.reports_assertion(value))
            }
            _ => false,
        }
    }

    /// Whether the compiler can evaluate an operation, apart from the storage that it uses.
    fn is_evaluated(&self, id: MirOperationId, kind: &MirOperationKind) -> bool {
        match kind {
            MirOperationKind::Call(call) => self.evaluates_call(id, call),
            // An operation without a contract is one that the compiler adds.
            MirOperationKind::Memory(memory) => memory.contract().is_none_or(|contract| contract.constant().is_some()),
            MirOperationKind::NumericConversion { contract, .. } => {
                contract.as_ref().is_none_or(|contract| contract.constant().is_some())
            }
            MirOperationKind::AnonymousCallable(_) => {
                let lambda = self
                    .unit
                    .operation(id)
                    .and_then(|operation| operation.result())
                    .and_then(|result| self.unit.value(result))
                    .expect("a lambda is a value");

                is_constant_callable(self.loans.loans.values(), lambda.ty())
            }
            MirOperationKind::Async(operation) => matches!(operation, MirAsyncOperation::PublishTerminalState { .. }),
            MirOperationKind::Host(_) => false,
            _ => true,
        }
    }

    fn initializes_constant(&self) -> bool {
        matches!(self.unit.key(), MirUnitKey::Bound(key)
            if key.computes_constant())
    }

    pub(super) fn initializes_static(&self) -> bool {
        matches!(self.unit.key(), MirUnitKey::Bound(key) if key.is_static_initializer())
    }

    fn evaluates_call(&self, id: MirOperationId, call: &MirCall) -> bool {
        match call.target() {
            MirCallTarget::Predicate(_) => true,
            MirCallTarget::Runtime(runtime) => runtime.is_cleanup_shield(),
            MirCallTarget::DefaultValue { .. } => self.code.defaults.get(&id).is_some_and(|facts| facts.is_constant()),
            _ => {
                matches!(call.result(), BoundCallResult::Immediate(_))
                    && calls_constant(self.unit, self.loans.loans.values(), call)
            }
        }
    }

    /// Returns where the body uses storage that the compiler has no value for.
    fn unevaluated_accesses(&self, blocks: &[MirBlockId]) -> BTreeSet<BodyLocation> {
        let Self { unit, facts, loans, .. } = *self;
        let mut found = BTreeSet::new();

        let is_condition = matches!(unit.key(), MirUnitKey::Bound(key) if key.kind().states_conditions());
        let initializes_static = self.initializes_static();

        for block in blocks {
            let data = unit.block(*block).expect("a reached block belongs to its body");

            let locations = data
                .operations()
                .iter()
                .map(|id| BodyLocation::Operation(*id))
                .chain([BodyLocation::Terminator(*block)]);

            for location in locations {
                self.for_each_access(location, |storage, projections, effect| {
                    // The initializer of a static may have the address of another one.
                    let takes_address = initializes_static
                        && effect == MirPlaceEffect::Borrow(BorrowKind::Shared)
                        && projections.is_empty();

                    // A condition only observes its inputs.
                    let consumes_input = is_condition && effect == MirPlaceEffect::Move && self.is_input(storage);

                    if self.is_shared_storage(storage) && !takes_address || consumes_input {
                        found.insert(location);
                    }
                });
            }

            // Only there can a reference lead to a static.
            if initializes_static {
                let analysis = LoanAnalysis::new(unit, facts, &loans.loans);

                loans.held.replay(&analysis, unit, *block, |location, state| {
                    self.for_each_access(location, |storage, projections, effect| {
                        if self.reads_static(state, storage, projections, effect) {
                            found.insert(location);
                        }
                    });
                });
            }
        }

        found
    }

    /// Visits the places that a location uses, with those that only its edges use.
    fn for_each_access(
        &self,
        location: BodyLocation,
        mut visit: impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect),
    ) {
        match location {
            BodyLocation::Operation(id) => {
                let kind = self.unit.operation(id).expect("a location belongs to its body").kind();

                // The cleanup plan says which of the candidates end a value.
                if !matches!(kind, MirOperationKind::Cleanup { .. }) {
                    kind.for_each_place_effect(visit);
                }
            }
            BodyLocation::Terminator(block) => {
                let kind = terminator(self.unit, block);

                kind.for_each_place_effect(&mut visit);
                kind.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
            }
        }
    }

    /// Whether an access gets to the value of a static through a reference. Borrowing all of it again doesn't.
    fn reads_static(
        &self,
        state: &LoanState,
        storage: MirStorageId,
        projections: &[MirProjection],
        effect: MirPlaceEffect,
    ) -> bool {
        let borrows_again = effect == MirPlaceEffect::Borrow(BorrowKind::Shared)
            && projections
                .iter()
                .all(|projection| matches!(projection.kind(), MirProjectionKind::Dereference));

        let (storage, projections) = self.facts.move_paths().named(storage, projections);

        if borrows_again || !is_behind_reference(&projections) {
            return false;
        }

        let loans = &self.loans.loans;
        let mut held = DenseSet::empty(loans.len());

        state.add_storage_loans(loans, storage, &mut held);

        held.iter().any(|loan| {
            let loan = loans.loan(loan);

            loan.is_made_by_body() && self.is_shared_storage(loan.place().storage())
        })
    }

    fn is_input(&self, storage: MirStorageId) -> bool {
        matches!(
            self.unit
                .storage(storage)
                .expect("an accessed storage belongs to its body")
                .kind(),
            MirStorageKind::Parameter(_) | MirStorageKind::BorrowedParameter(_)
        )
    }
}
