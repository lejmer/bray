use bray_ir::{
    MirOperand, MirOperation, MirOperationId, MirPlaceEffect, MirProjection, MirStorageId, MirSuccessor,
    MirTerminatorKind, MirUnit, MirValueId,
};

use super::dataflow::BackwardAnalysis;
use super::dense::{DenseIndex, DenseSet};
use super::loans::{Holder, Loans, is_behind_reference};

/// A storage or value slot of one body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Slot(u32);

impl DenseIndex for Slot {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("slots fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX slots"))
    }
}

/// Which storage and values a body may still read after one point.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LivenessState {
    storages: DenseSet<Slot>,
    values: DenseSet<Slot>,
}

impl LivenessState {
    fn empty(unit: &MirUnit) -> Self {
        Self {
            storages: DenseSet::empty(unit.storages().len()),
            values: DenseSet::empty(unit.values().len()),
        }
    }

    /// Returns whether the body may still read the storage's current value.
    pub fn is_storage_live(&self, storage: MirStorageId) -> bool {
        self.storages.contains(Slot(storage.slot()))
    }

    /// Returns whether the body may still read the value.
    pub fn is_value_live(&self, value: MirValueId) -> bool {
        self.values.contains(Slot(value.slot()))
    }

    /// Returns whether the body may still read what holds a loan.
    pub(super) fn is_live(&self, holder: &Holder) -> bool {
        match holder {
            Holder::Storage(storage) => self.is_storage_live(*storage),
            Holder::Value(value) => self.is_value_live(*value),
        }
    }

    fn use_value(&mut self, operand: &MirOperand) {
        if let MirOperand::Value(value) = operand {
            self.values.insert(Slot(value.slot()));
        }
    }
}

/// Finds where the borrows in each storage and value may still be used.
///
/// Reading a part that can't contain a borrow uses none, unless the access goes through a reference.
///
/// A whole write ends the storage's old value, and a write through a dereference reads the reference. Ending a value
/// counts as a read only when its cleanup runs code that can observe it, which the caller decides from the value's
/// type.
#[derive(Clone, Copy)]
pub struct LivenessAnalysis<'body> {
    unit: &'body MirUnit,
    loans: &'body Loans<'body>,
    end_reads: &'body dyn Fn(MirStorageId) -> bool,
}

impl<'body> LivenessAnalysis<'body> {
    /// Prepares the analysis of one body.
    pub fn new(
        unit: &'body MirUnit,
        loans: &'body Loans<'body>,
        end_reads: &'body dyn Fn(MirStorageId) -> bool,
    ) -> Self {
        Self { unit, loans, end_reads }
    }

    /// Applies effects in reverse evaluation order, so each one sees the state after it.
    fn apply_effects(
        &self,
        state: &mut LivenessState,
        visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        let mut effects = Vec::new();

        visit(&mut |storage, projections, effect| {
            let behind_reference = is_behind_reference(projections);
            let can_hold = behind_reference || self.loans.can_hold(storage, projections);

            effects.push((storage, projections.is_empty(), behind_reference, can_hold, effect));
        });

        for (storage, whole, behind_reference, can_hold, effect) in effects.into_iter().rev() {
            let slot = Slot(storage.slot());

            match effect {
                MirPlaceEffect::Read
                | MirPlaceEffect::Measure
                | MirPlaceEffect::Move
                | MirPlaceEffect::Borrow(_)
                | MirPlaceEffect::Update => {
                    if can_hold {
                        state.storages.insert(slot);
                    }
                }
                _ if behind_reference => state.storages.insert(slot),
                MirPlaceEffect::End if (self.end_reads)(storage) => state.storages.insert(slot),
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign | MirPlaceEffect::End if whole => {
                    state.storages.remove(slot);
                }
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign | MirPlaceEffect::End => {}
            }
        }
    }
}

impl BackwardAnalysis for LivenessAnalysis<'_> {
    type State = LivenessState;

    fn unreached(&self) -> Self::State {
        LivenessState::empty(self.unit)
    }

    fn exit(&self) -> Self::State {
        LivenessState::empty(self.unit)
    }

    fn apply_operation(&self, state: &mut Self::State, _: MirOperationId, operation: &MirOperation) {
        if let Some(result) = operation.result() {
            state.values.remove(Slot(result.slot()));
        }

        self.apply_effects(state, |visit| operation.kind().for_each_place_effect(visit));

        operation.kind().for_each_operand(|operand| state.use_value(operand));
    }

    fn apply_terminator(&self, state: &mut Self::State, terminator: &MirTerminatorKind) {
        self.apply_effects(state, |visit| terminator.for_each_place_effect(visit));

        terminator.for_each_input(|operand| state.use_value(operand));
    }

    fn apply_edge(&self, state: &mut Self::State, successor: &MirSuccessor<'_>) {
        let target = self
            .unit
            .block(successor.target())
            .unwrap_or_else(|| panic!("successor {:?} belongs to its body", successor.target()));

        for parameter in target.parameters() {
            state.values.remove(Slot(parameter.slot()));
        }

        self.apply_effects(state, |visit| successor.for_each_place_effect(visit));

        for argument in successor.arguments() {
            argument.for_each_operand(|operand| state.use_value(operand));
        }
    }

    fn join(&self, state: &mut Self::State, incoming: &Self::State) -> bool {
        let storages = state.storages.union_with(&incoming.storages);
        let values = state.values.union_with(&incoming.values);

        storages || values
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirBlockId, MirEdge, MirOperand, MirStorageId, MirStorageKind, MirUnit};

    use bray_symbols::{BorrowKind, SemanticValueStore};

    use super::{LivenessAnalysis, LivenessState};
    use crate::body::dataflow::{BodyLocation, solve_backward};
    use crate::body::facts::BodyFacts;
    use crate::body::loans::Loans;
    use crate::body::test_support::{Body, RETURN, branch, goto, rules};

    /// Returns the liveness state before each location of `block`, in execution order.
    fn states(
        (unit, values): &(MirUnit, SemanticValueStore),
        block: MirBlockId,
        end_reads: bool,
    ) -> Vec<(BodyLocation, LivenessState)> {
        let facts = BodyFacts::new(unit);
        let end_reads = move |_: MirStorageId| end_reads;
        let loans = Loans::new(unit, &facts, values, rules(&|_| true));
        let analysis = LivenessAnalysis::new(unit, &loans, &end_reads);
        let results = solve_backward(unit, &facts, &analysis);
        let mut states = Vec::new();

        results.replay(&analysis, unit, &facts, block, |location, state| {
            states.push((location, state.clone()))
        });

        // The replay runs against execution order.
        states.reverse();

        states
    }

    fn storage_liveness(body: &(MirUnit, SemanticValueStore), block: MirBlockId, storage: MirStorageId) -> Vec<bool> {
        states(body, block, false)
            .iter()
            .map(|(_, state)| state.is_storage_live(storage))
            .collect()
    }

    #[test]
    fn a_value_is_live_from_its_definition_to_its_last_use() {
        let mut body = Body::new();
        let local = body.storage(MirStorageKind::Local);

        let [first, second] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();

        body.store(entry, &local, MirOperand::Copy(first.clone()));

        let borrow = body.borrow(entry, BorrowKind::Shared, &local);

        body.store(entry, &first, MirOperand::Value(borrow));
        body.store(entry, &second, MirOperand::Copy(local.clone()));
        body.end(entry, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(
            states(&body, entry, false)
                .iter()
                .map(|(_, state)| state.is_value_live(borrow))
                .collect::<Vec<_>>(),
            [false, false, true, false, false]
        );
    }

    #[test]
    fn a_storage_read_on_one_branch_is_live_before_the_branch_only() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let [entry, reading, skipping] = [body.block(), body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(reading, []), MirEdge::new(skipping, [])));
        body.store(reading, &sink, MirOperand::Copy(local.clone()));
        body.end(reading, RETURN);
        body.end(skipping, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(storage_liveness(&body, entry, local.storage()), [false, true]);
        assert_eq!(storage_liveness(&body, reading, local.storage()), [true, false]);
        assert_eq!(storage_liveness(&body, skipping, local.storage()), [false]);
    }

    #[test]
    fn a_storage_the_broadcast_reads_is_live_until_the_frame_resumes() {
        let mut body = Body::frame();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let [entry, broadcast, resumed] = [body.block(), body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter));
        body.suspend(entry, broadcast, resumed);
        body.store(broadcast, &sink, MirOperand::Copy(local.clone()));
        body.end(broadcast, RETURN);
        body.end(resumed, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(storage_liveness(&body, entry, local.storage()), [false, true]);
        assert_eq!(storage_liveness(&body, resumed, local.storage()), [false]);
    }

    #[test]
    fn a_storage_read_in_a_loop_stays_live_across_the_back_edge() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let [entry, header, looped, exit] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(header));
        body.end(header, branch(&parameter, MirEdge::new(looped, []), MirEdge::new(exit, [])));
        body.store(looped, &sink, MirOperand::Copy(local.clone()));
        body.end(looped, goto(header));
        body.end(exit, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(storage_liveness(&body, header, local.storage()), [true]);
        assert_eq!(storage_liveness(&body, exit, local.storage()), [false]);
    }

    #[test]
    fn ending_a_value_reads_it_only_when_its_cleanup_can_observe_it() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &local, MirOperand::Copy(parameter));
        body.destroy(entry, &local);
        body.end(entry, RETURN);

        let body = body.finish_with_constants(entry);

        let live = |end_reads| {
            states(&body, entry, end_reads)
                .iter()
                .map(|(_, state)| state.is_storage_live(local.storage()))
                .collect::<Vec<_>>()
        };

        assert_eq!(live(true), [false, true, false]);
        assert_eq!(live(false), [false, false, false]);
    }

    #[test]
    fn an_edge_argument_is_live_before_the_edge_and_its_parameter_after_it() {
        let mut body = Body::new();
        let local = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let [entry, target] = [body.block(), body.block()];

        let borrow = body.borrow(entry, BorrowKind::Shared, &local);
        let parameter = body.parameter(target);

        body.end(entry, goto_with(target, borrow));
        body.store(target, &sink, MirOperand::Value(parameter));
        body.end(target, RETURN);

        let body = body.finish_with_constants(entry);

        let [(_, before_borrow), (_, before_edge)] = states(&body, entry, false).try_into().expect("two locations");

        let [(_, in_target), _] = states(&body, target, false).try_into().expect("two locations");

        assert!(!before_borrow.is_value_live(borrow));
        assert!(before_edge.is_value_live(borrow) && !before_edge.is_value_live(parameter));
        assert!(in_target.is_value_live(parameter) && !in_target.is_value_live(borrow));
    }

    fn goto_with(target: MirBlockId, value: bray_ir::MirValueId) -> bray_ir::MirTerminatorKind {
        bray_ir::MirTerminatorKind::Goto(MirEdge::new(target, [MirOperand::Value(value)]))
    }
}
