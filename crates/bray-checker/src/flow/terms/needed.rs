use bray_ir::{
    MirOperation, MirOperationId, MirPlaceEffect, MirProjection, MirStorageId, MirStorageKind, MirSuccessor,
    MirTerminatorKind, MirUnit,
};

use bray_symbols::TypeId;

use crate::flow::dataflow::{BackwardAnalysis, BackwardResults, solve_backward};
use crate::flow::dense::DenseSet;
use crate::flow::facts::BodyFacts;
use crate::flow::paths::MovePathId;

/// Finds the storages whose values something can still speak of, going backward through the body.
///
/// A value that nothing speaks of again needs no name where paths meet, so what the paths know about it doesn't have to
/// be carried along.
struct NeededStorages<'body> {
    facts: &'body BodyFacts,
    /// The storages that stay needed in the whole body.
    always: DenseSet<MovePathId>,
}

/// Returns the storages whose values something can still speak of after each block starts. `can_have_requirements` says
/// whether a type can require something of its values.
pub(super) fn needed_storages(
    unit: &MirUnit,
    facts: &BodyFacts,
    can_have_requirements: &dyn Fn(TypeId) -> bool,
) -> BackwardResults<DenseSet<MovePathId>> {
    let paths = facts.move_paths();
    let mut always = DenseSet::empty(paths.len());

    // Promises speak of the inputs, the result and the statics where the body completes. There, a value also has to meet
    // what its type requires, even when nothing used it after its last change.
    for (id, storage) in unit.storages_with_ids() {
        if !matches!(storage.kind(), MirStorageKind::Local | MirStorageKind::Temporary)
            || can_have_requirements(storage.ty())
        {
            always.insert(paths.root(id));
        }
    }

    // A borrow can read the storage anywhere.
    for operation in unit.operations() {
        operation.kind().for_each_place_effect(|storage, _, effect| {
            if matches!(effect, MirPlaceEffect::Borrow(_)) {
                always.insert(paths.root(storage));
            }
        });
    }

    for storage in unit.required_proofs().iter().filter_map(|(_, proof)| proof.storage()) {
        always.insert(paths.root(storage));
    }

    solve_backward(unit, facts, &NeededStorages { facts, always })
}

impl NeededStorages<'_> {
    /// Applies the effects of one step: a storage that it writes whole isn't needed before it, unless it reads it too.
    fn apply(
        &self,
        state: &mut DenseSet<MovePathId>,
        effects: impl Fn(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        let paths = self.facts.move_paths();

        let writes =
            |projections: &[MirProjection], effect| projections.is_empty() && effect == MirPlaceEffect::Initialize;

        effects(&mut |storage, projections, effect| {
            if writes(projections, effect) {
                state.remove(paths.root(storage));
            }
        });

        effects(&mut |storage, projections, effect| {
            if !writes(projections, effect) {
                state.insert(paths.root(storage));
            }
        });

        state.union_with(&self.always);
    }
}

impl BackwardAnalysis for NeededStorages<'_> {
    type State = DenseSet<MovePathId>;

    fn unreached(&self) -> Self::State {
        self.always.clone()
    }

    fn exit(&self) -> Self::State {
        self.always.clone()
    }

    fn apply_operation(&self, state: &mut Self::State, _: MirOperationId, operation: &MirOperation) {
        self.apply(state, |visit| operation.kind().for_each_place_effect(visit));
    }

    fn apply_terminator(&self, state: &mut Self::State, terminator: &MirTerminatorKind) {
        self.apply(state, |visit| terminator.for_each_place_effect(visit));
    }

    fn apply_edge(&self, state: &mut Self::State, successor: &MirSuccessor<'_>) {
        self.apply(state, |visit| successor.for_each_place_effect(visit));
    }

    fn join(&self, state: &mut Self::State, incoming: &Self::State) -> bool {
        state.union_with(incoming)
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirBlockId, MirEdge, MirOperand, MirPlace, MirStorageKind};
    use bray_symbols::BorrowKind;

    use super::needed_storages;
    use crate::flow::facts::BodyFacts;
    use crate::flow::test_support::{Body, RETURN, branch, goto};

    /// Returns whether something can still speak of a place after each of these blocks starts.
    fn needed<const BLOCKS: usize>(
        body: Body,
        entry: MirBlockId,
        place: &MirPlace,
        blocks: [MirBlockId; BLOCKS],
    ) -> [bool; BLOCKS] {
        let (unit, _) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let needed = needed_storages(&unit, &facts, &|_| false);

        blocks.map(|block| needed.entry(block).contains(facts.move_paths().root(place.storage())))
    }

    #[test]
    fn a_variable_is_needed_up_to_its_last_read() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let [entry, reading, after] = [body.block(), body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(reading, []), MirEdge::new(after, [])));
        body.store(reading, &sink, MirOperand::Copy(local.clone()));
        body.end(reading, goto(after));
        body.end(after, RETURN);

        assert_eq!(needed(body, entry, &local, [entry, reading, after]), [false, true, false]);
    }

    #[test]
    fn a_variable_that_a_later_round_reads_is_needed_in_the_whole_loop() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let [entry, header, round, exit] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(header));
        body.store(header, &sink, MirOperand::Copy(local.clone()));
        body.end(header, branch(&parameter, MirEdge::new(round, []), MirEdge::new(exit, [])));
        body.end(round, goto(header));
        body.end(exit, RETURN);

        assert_eq!(needed(body, entry, &local, [header, round, exit]), [true, true, false]);
    }

    #[test]
    fn a_borrowed_variable_stays_needed_without_a_read() {
        let mut body = Body::new();
        let local = body.storage(MirStorageKind::Local);
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, after] = [body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter));
        body.borrow(entry, BorrowKind::Shared, &local);
        body.end(entry, goto(after));
        body.end(after, RETURN);

        assert_eq!(needed(body, entry, &local, [entry, after]), [true, true]);
    }

    #[test]
    fn a_variable_whose_type_can_have_requirements_stays_needed_without_a_read() {
        let mut body = Body::new();
        let local = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.end(entry, RETURN);

        let (unit, _) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);

        let is_needed = |can_have_requirements| {
            needed_storages(&unit, &facts, &|_| can_have_requirements)
                .entry(entry)
                .contains(facts.move_paths().root(local.storage()))
        };

        assert_eq!([false, true].map(is_needed), [false, true]);
    }

    #[test]
    fn a_parameter_stays_needed_without_a_read() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let entry = body.block();

        body.end(entry, RETURN);

        assert_eq!(needed(body, entry, &parameter, [entry]), [true]);
    }
}
