use bray_ir::{
    MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId, MirStorageKind, MirSuccessor, MirTerminatorKind,
    MirUnit,
};

use super::dataflow::ForwardAnalysis;
use super::dense::DenseSet;
use super::facts::{BodyFacts, MovePathId, MovePaths};

/// Whether a move path holds a value at one point of a body.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InitializationStatus {
    /// Every part is initialized on every path.
    Initialized,
    /// No part is initialized on any path.
    Uninitialized,
    /// Some paths or some parts are initialized and others aren't.
    Partly,
}

/// Which move paths may hold a value, and which may not, at one point of a body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InitializationState {
    maybe_initialized: DenseSet<MovePathId>,
    maybe_uninitialized: DenseSet<MovePathId>,
}

impl InitializationState {
    fn unreached(paths: &MovePaths) -> Self {
        Self {
            maybe_initialized: DenseSet::empty(paths.len()),
            maybe_uninitialized: DenseSet::empty(paths.len()),
        }
    }

    /// Returns whether a path and every part of it hold a value.
    pub fn status(&self, paths: &MovePaths, path: MovePathId) -> InitializationStatus {
        let mut initialized = false;
        let mut uninitialized = false;

        paths.for_each_in(path, |part| {
            initialized |= self.maybe_initialized.contains(part);
            uninitialized |= self.maybe_uninitialized.contains(part);
        });

        match (initialized, uninitialized) {
            (true, false) => InitializationStatus::Initialized,
            (false, true) => InitializationStatus::Uninitialized,
            (true, true) => InitializationStatus::Partly,
            (false, false) => panic!("the status of {path:?} is asked at a point no path reaches"),
        }
    }

    fn initialize(&mut self, paths: &MovePaths, path: MovePathId) {
        paths.for_each_in(path, |part| {
            self.maybe_initialized.insert(part);
            self.maybe_uninitialized.remove(part);
        });
    }

    fn uninitialize(&mut self, paths: &MovePaths, path: MovePathId) {
        paths.for_each_in(path, |part| {
            self.maybe_initialized.remove(part);
            self.maybe_uninitialized.insert(part);
        });
    }
}

/// Tracks which parts of a body's storage hold a value, through moves, writes and the end of values.
///
/// A place behind a dereference, an index or a slice doesn't change initialization. Moving out of one is an ownership
/// error that the ownership check reports.
#[derive(Clone, Copy, Debug)]
pub struct InitializationAnalysis<'body> {
    unit: &'body MirUnit,
    facts: &'body BodyFacts,
}

impl<'body> InitializationAnalysis<'body> {
    /// Prepares the analysis of one body.
    pub const fn new(unit: &'body MirUnit, facts: &'body BodyFacts) -> Self {
        Self { unit, facts }
    }

    fn apply(
        &self,
        state: &mut InitializationState,
        storage: MirStorageId,
        projections: &[MirProjection],
        effect: MirPlaceEffect,
    ) {
        let paths = self.facts.move_paths();

        let Some(path) = paths.exact(storage, projections) else {
            return;
        };

        match effect {
            MirPlaceEffect::Move | MirPlaceEffect::End => state.uninitialize(paths, path),
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign => state.initialize(paths, path),
            MirPlaceEffect::Read | MirPlaceEffect::Borrow(_) | MirPlaceEffect::Update => {}
        }
    }
}

impl ForwardAnalysis for InitializationAnalysis<'_> {
    type State = InitializationState;

    fn unreached(&self) -> Self::State {
        InitializationState::unreached(self.facts.move_paths())
    }

    fn entry(&self) -> Self::State {
        let paths = self.facts.move_paths();
        let mut state = InitializationState::unreached(paths);

        for (storage, data) in self.unit.storages_with_ids() {
            if starts_initialized(data.kind()) {
                state.initialize(paths, paths.root(storage));
            } else {
                state.uninitialize(paths, paths.root(storage));
            }
        }

        state
    }

    fn apply_operation(&self, state: &mut Self::State, operation: &MirOperationKind) {
        operation.for_each_place_effect(|storage, projections, effect| self.apply(state, storage, projections, effect));
    }

    fn apply_terminator(&self, state: &mut Self::State, terminator: &MirTerminatorKind) {
        terminator
            .for_each_place_effect(|storage, projections, effect| self.apply(state, storage, projections, effect));
    }

    fn apply_edge(&self, state: &mut Self::State, successor: &MirSuccessor<'_>) {
        successor.for_each_place_effect(|storage, projections, effect| self.apply(state, storage, projections, effect));
    }

    fn join(&self, state: &mut Self::State, incoming: &Self::State) -> bool {
        let initialized = state.maybe_initialized.union_with(&incoming.maybe_initialized);
        let uninitialized = state.maybe_uninitialized.union_with(&incoming.maybe_uninitialized);

        initialized || uninitialized
    }
}

/// Storage the caller, the runtime or the program provides holds a value when the body starts.
const fn starts_initialized(kind: &MirStorageKind) -> bool {
    match kind {
        MirStorageKind::Parameter(_)
        | MirStorageKind::BorrowedParameter(_)
        | MirStorageKind::Static(_)
        | MirStorageKind::NativeStatic(_)
        | MirStorageKind::CurrentFrame
        | MirStorageKind::CurrentTask
        | MirStorageKind::ChildTask => true,
        MirStorageKind::Local
        | MirStorageKind::Temporary
        | MirStorageKind::BroadcastLocal
        | MirStorageKind::FrameCompletion
        | MirStorageKind::Return
        | MirStorageKind::InactiveFrame => false,
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::{
        MirBlockId, MirBlockKind, MirEdge, MirOperand, MirOperationKind, MirPlace, MirProjection, MirProjectionKind,
        MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind,
    };
    use bray_symbols::TypeId;

    use super::{InitializationAnalysis, InitializationStatus};
    use crate::body::dataflow::{BodyLocation, ForwardResults, solve_forward};
    use crate::body::facts::BodyFacts;

    struct Body {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        ty: TypeId,
    }

    impl Body {
        fn new() -> Self {
            let bound = bray_testing::test_bound_unit(7);

            let builder = MirUnitBuilder::for_bound(
                bray_mir_construction::MirConstructionCapability::obtain(),
                bound.identity(),
                MirUnitKind::Synchronous,
                bray_testing::test_mir_target(),
            );

            let ty = bray_symbols::SemanticValueStore::try_new()
                .expect("test semantic value store is available")
                .intern_type(bray_symbols::TypeData::tuple([]))
                .expect("the unit type interns");

            Self {
                builder,
                source: MirSourceAnchor::from(bound.key().source()),
                ty,
            }
        }

        fn storage(&mut self, kind: MirStorageKind) -> MirPlace {
            let storage = self
                .builder
                .push_storage(self.source.clone(), kind, self.ty)
                .expect("test storage fits");

            MirPlace::new(storage, [], self.ty)
        }

        fn block(&mut self) -> MirBlockId {
            self.builder
                .push_block(self.source.clone(), MirBlockKind::Ordinary)
                .expect("test block fits")
        }

        fn store(&mut self, block: MirBlockId, destination: &MirPlace, value: MirOperand) {
            self.builder
                .push_operation(
                    block,
                    self.source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: destination.clone(),
                        value,
                    },
                    None,
                )
                .expect("test operation fits");
        }

        fn end(&mut self, block: MirBlockId, terminator: MirTerminatorKind) {
            self.builder.set_terminator(block, self.source.clone(), terminator);
        }

        fn part(&self, place: &MirPlace, ordinal: u32) -> MirPlace {
            place.project(MirProjectionKind::TupleField(ordinal), self.ty)
        }

        fn finish(self, entry: MirBlockId) -> MirUnit {
            self.builder.finish(entry)
        }
    }

    fn goto(target: MirBlockId) -> MirTerminatorKind {
        MirTerminatorKind::Goto(MirEdge::new(target, []))
    }

    fn branch(condition: &MirPlace, then: MirEdge, otherwise: MirEdge) -> MirTerminatorKind {
        MirTerminatorKind::Branch {
            condition: MirOperand::Copy(condition.clone()),
            then_edge: then,
            else_edge: otherwise,
        }
    }

    const RETURN: MirTerminatorKind = MirTerminatorKind::Return { value: None, report: None };

    /// Solves the analysis and returns each place's status before the terminator of `block`.
    fn statuses(unit: &MirUnit, block: MirBlockId, places: &[&MirPlace]) -> Vec<InitializationStatus> {
        let facts = BodyFacts::new(unit);
        let analysis = InitializationAnalysis::new(unit, &facts);
        let results: ForwardResults<_> = solve_forward(unit, &facts, &analysis);
        let mut statuses = Vec::new();

        results.replay(&analysis, unit, block, |location, state| {
            if location == BodyLocation::Terminator(block) {
                let paths = facts.move_paths();

                statuses = places
                    .iter()
                    .map(|place| {
                        let path = paths
                            .exact(place.storage(), place.projections())
                            .expect("test places are exact move paths");

                        state.status(paths, path)
                    })
                    .collect();
            }
        });

        statuses
    }

    #[test]
    fn a_move_on_one_branch_leaves_the_join_partly_initialized() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let moved = body.storage(MirStorageKind::Temporary);

        let [entry, moving, keeping, join] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(keeping, [])));
        body.store(moving, &moved, MirOperand::Move(local.clone()));
        body.end(moving, goto(join));
        body.end(keeping, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);

        assert_eq!(
            statuses(&unit, moving, &[&parameter, &local, &moved]),
            [
                InitializationStatus::Initialized,
                InitializationStatus::Uninitialized,
                InitializationStatus::Initialized,
            ]
        );

        assert_eq!(
            statuses(&unit, join, &[&local, &moved]),
            [InitializationStatus::Partly, InitializationStatus::Partly]
        );
    }

    #[test]
    fn moving_a_part_leaves_its_siblings_initialized_until_the_whole_value_is_written_again() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let pair = body.storage(MirStorageKind::Local);
        let moved = body.storage(MirStorageKind::Temporary);

        let (first, second) = (body.part(&pair, 0), body.part(&pair, 1));

        let [entry, written] = [body.block(), body.block()];

        body.store(entry, &pair, MirOperand::Copy(parameter.clone()));
        body.store(entry, &moved, MirOperand::Move(first.clone()));
        body.store(entry, &moved, MirOperand::Copy(second.clone()));
        body.end(entry, goto(written));
        body.store(written, &pair, MirOperand::Copy(parameter));
        body.end(written, RETURN);

        let unit = body.finish(entry);

        assert_eq!(
            statuses(&unit, entry, &[&pair, &first, &second]),
            [
                InitializationStatus::Partly,
                InitializationStatus::Uninitialized,
                InitializationStatus::Initialized,
            ]
        );

        assert_eq!(
            statuses(&unit, written, &[&pair, &first]),
            [
                InitializationStatus::Initialized,
                InitializationStatus::Initialized
            ]
        );
    }

    #[test]
    fn a_move_in_a_loop_body_reaches_the_loop_header_through_the_back_edge() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);
        let moved = body.storage(MirStorageKind::Temporary);

        let [entry, header, looped, exit] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &local, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(header));
        body.end(header, branch(&parameter, MirEdge::new(looped, []), MirEdge::new(exit, [])));
        body.store(looped, &moved, MirOperand::Move(local.clone()));
        body.end(looped, goto(header));
        body.end(exit, RETURN);

        let unit = body.finish(entry);

        assert_eq!(statuses(&unit, header, &[&local]), [InitializationStatus::Partly]);
    }

    #[test]
    fn an_edge_argument_moves_its_place_only_on_that_edge() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);

        let [entry, moving, keeping] = [body.block(), body.block(), body.block()];

        body.builder
            .push_block_parameter(moving, body.source.clone(), body.ty)
            .expect("test block parameter fits");

        body.store(entry, &local, MirOperand::Copy(parameter.clone()));

        body.end(
            entry,
            branch(
                &parameter,
                MirEdge::new(moving, [MirOperand::Move(local.clone())]),
                MirEdge::new(keeping, []),
            ),
        );

        body.end(moving, RETURN);
        body.end(keeping, RETURN);

        let unit = body.finish(entry);

        assert_eq!(statuses(&unit, moving, &[&local]), [InitializationStatus::Uninitialized]);

        assert_eq!(statuses(&unit, keeping, &[&local]), [InitializationStatus::Initialized]);
    }

    #[test]
    fn a_place_behind_a_dereference_is_not_a_move_path() {
        let mut body = Body::new();
        let reference = body.storage(MirStorageKind::Parameter(0));
        let entry = body.block();
        let behind = MirProjection::new(MirProjectionKind::Dereference, body.ty, body.ty);

        body.end(entry, RETURN);

        let unit = body.finish(entry);
        let facts = BodyFacts::new(&unit);

        assert_eq!(facts.move_paths().exact(reference.storage(), &[behind]), None);
    }
}
