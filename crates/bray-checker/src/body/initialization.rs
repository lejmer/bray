use std::collections::HashSet;

use bray_ir::{
    MirBlockId, MirOperation, MirOperationId, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId,
    MirStorageKind, MirSuccessor, MirTerminatorKind, MirUnit,
};

use super::dataflow::{BodyLocation, ForwardAnalysis, ForwardResults};
use super::dense::DenseSet;
use super::facts::BodyFacts;
use super::paths::{MovePathId, MovePaths, PathReach};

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
    /// The paths that may hold a value while the path directly around them doesn't, or the other way around. Two paths
    /// that may each be initialized and uninitialized can still always agree, which the other sets don't tell.
    maybe_apart: DenseSet<MovePathId>,
}

impl InitializationState {
    fn unreached(paths: &MovePaths) -> Self {
        Self {
            maybe_initialized: DenseSet::empty(paths.len()),
            maybe_uninitialized: DenseSet::empty(paths.len()),
            maybe_apart: DenseSet::empty(paths.len()),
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

    /// Returns whether a path or some part of it may hold a value.
    pub(super) fn may_hold(&self, paths: &MovePaths, path: MovePathId) -> bool {
        let mut holds = false;

        paths.for_each_in(path, |part| holds |= self.maybe_initialized.contains(part));

        holds
    }

    /// Returns whether a path's own value holds, apart from parts the body names separately.
    pub(super) fn own_state(&self, path: MovePathId) -> (bool, bool) {
        (self.maybe_initialized.contains(path), self.maybe_uninitialized.contains(path))
    }

    /// Returns whether a path and every part of it hold a value on the same control-flow paths.
    pub(super) fn holds_together(&self, paths: &MovePaths, path: MovePathId) -> bool {
        let mut together = true;

        paths.for_each_in(path, |part| together &= part == path || !self.maybe_apart.contains(part));

        together
    }

    /// Gives a path and every part of it one state.
    fn replace(&mut self, paths: &MovePaths, path: MovePathId, initialized: bool) {
        let apart = self.differs_around(paths, path, initialized);

        paths.for_each_in(path, |part| {
            self.maybe_initialized.set(part, initialized);
            self.maybe_uninitialized.set(part, !initialized);
            self.maybe_apart.set(part, part == path && apart);
        });
    }

    /// Adds the state an effect leaves in a path and every part of it when it reaches them, without removing what they
    /// held.
    fn gain(&mut self, paths: &MovePaths, path: MovePathId, initialized: bool) {
        // The effect reaches the parts whenever it reaches the path, so they differ from it only where they already did.
        if self.differs_around(paths, path, initialized) {
            self.maybe_apart.insert(path);
        }

        paths.for_each_in(path, |part| self.gain_own(part, initialized));
    }

    /// Adds the state an effect leaves in some part of a path that the body doesn't name.
    fn gain_inside(&mut self, paths: &MovePaths, path: MovePathId, initialized: bool) {
        if self.differs_around(paths, path, initialized) {
            self.maybe_apart.insert(path);
        }

        for part in paths.children(path) {
            self.maybe_apart.insert(*part);
        }

        self.gain_own(path, initialized);
    }

    /// Gives the path for any element of each array around `path` its value back once every element has one. This needs
    /// arrays that lose only elements the body names, because no other write says which element it puts back.
    fn restore_elements(&mut self, paths: &MovePaths, path: MovePathId) {
        let mut inner = path;

        while let Some(around) = paths.parent(inner) {
            inner = around;

            let Some(elements) = paths.elements(around) else {
                continue;
            };

            let is_whole = self.own_state(around) == (true, false)
                && paths
                    .children(around)
                    .iter()
                    .all(|part| *part == elements || self.status(paths, *part) == InitializationStatus::Initialized);

            if !is_whole {
                return;
            }

            self.replace(paths, elements, true);
        }
    }

    fn gain_own(&mut self, path: MovePathId, initialized: bool) {
        if initialized {
            self.maybe_initialized.insert(path);
        } else {
            self.maybe_uninitialized.insert(path);
        }
    }

    /// Returns whether the path directly around `path` may have another state than `initialized`.
    fn differs_around(&self, paths: &MovePaths, path: MovePathId, initialized: bool) -> bool {
        paths.parent(path).is_some_and(|around| {
            if initialized {
                self.maybe_uninitialized.contains(around)
            } else {
                self.maybe_initialized.contains(around)
            }
        })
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

    pub(super) fn apply(
        &self,
        state: &mut InitializationState,
        storage: MirStorageId,
        projections: &[MirProjection],
        effect: MirPlaceEffect,
    ) {
        let paths = self.facts.move_paths();

        let initialized = match effect {
            MirPlaceEffect::Move | MirPlaceEffect::End => false,
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign => true,
            MirPlaceEffect::Read | MirPlaceEffect::Measure | MirPlaceEffect::Borrow(_) | MirPlaceEffect::Update => {
                return;
            }
        };

        let mut written = None;

        let tracked = paths.reach(storage, projections, |path, reach| match reach {
            PathReach::Exactly => {
                state.replace(paths, path, initialized);
                written = initialized.then_some(path);
            }
            PathReach::Maybe => state.gain(paths, path, initialized),
            PathReach::MaybeInside => state.gain_inside(paths, path, initialized),
        });

        // A place behind a dereference is never moved, and a slice is a view that holds no value of its own.
        assert!(
            tracked
                || effect != MirPlaceEffect::Move
                || !projections
                    .iter()
                    .any(|projection| matches!(projection.kind(), MirProjectionKind::Slice { .. })),
            "moving out of a slice of {storage:?} has no value to move"
        );

        if let Some(written) = written
            && !paths.loses_any_element(paths.named(storage, projections).0)
        {
            state.restore_elements(paths, written);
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
            state.replace(paths, paths.root(storage), starts_initialized(data.kind()));
        }

        state
    }

    fn apply_operation(&self, state: &mut Self::State, _: MirOperationId, operation: &MirOperation) {
        operation
            .kind()
            .for_each_place_effect(|storage, projections, effect| self.apply(state, storage, projections, effect));
    }

    fn apply_terminator(&self, state: &mut Self::State, _: MirBlockId, terminator: &MirTerminatorKind) {
        terminator
            .for_each_place_effect(|storage, projections, effect| self.apply(state, storage, projections, effect));
    }

    fn apply_edge(&self, state: &mut Self::State, _: MirBlockId, successor: &MirSuccessor<'_>) {
        successor.for_each_place_effect(|storage, projections, effect| self.apply(state, storage, projections, effect));
    }

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        let initialized = state.maybe_initialized.union_with(&incoming.maybe_initialized);
        let uninitialized = state.maybe_uninitialized.union_with(&incoming.maybe_uninitialized);
        let apart = state.maybe_apart.union_with(&incoming.maybe_apart);

        initialized || uninitialized || apart
    }
}

/// Storage the caller, the runtime or the program provides holds a value when the body starts.
pub(super) const fn starts_initialized(kind: &MirStorageKind) -> bool {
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

/// Returns the latest points before `at` where `path` holds a value on every way through them. Together they cover
/// every way that reaches `at` with the value, so what holds at each of them holds for the value that ends at `at`.
pub(super) fn initialized_before(
    unit: &MirUnit,
    facts: &BodyFacts,
    analysis: &InitializationAnalysis<'_>,
    results: &ForwardResults<InitializationState>,
    at: BodyLocation,
    path: MovePathId,
) -> Vec<BodyLocation> {
    let mut found = Vec::new();
    let mut visited = HashSet::new();
    let mut pending = facts.predecessors(facts.block(at)).to_vec();

    while let Some(block) = pending.pop() {
        if !visited.insert(block) || facts.position(block).is_none() {
            continue;
        }

        let end = BodyLocation::Terminator(block);
        let mut state = None;

        results.replay(analysis, unit, block, |location, current| {
            if location == end {
                state = Some(current.own_state(path));
            }
        });

        match state.expect("a reached block has a terminator") {
            (true, false) => found.push(end),
            (true, true) => pending.extend(facts.predecessors(block)),
            (false, _) => {}
        }
    }

    found
}

#[cfg(test)]
mod tests {
    use bray_ir::{
        MirBlockId, MirEdge, MirOperand, MirPlace, MirProjection, MirProjectionKind, MirStorageKind, MirUnit,
    };

    use super::InitializationStatus;
    use crate::body::facts::BodyFacts;
    use crate::body::test_support::{Body, RETURN, branch, exact_path, goto, initialization_before_terminator};

    /// Returns each place's status before the terminator of `block`.
    fn statuses(unit: &MirUnit, block: MirBlockId, places: &[&MirPlace]) -> Vec<InitializationStatus> {
        initialization_before_terminator(unit, block, |paths, state| {
            places
                .iter()
                .map(|place| state.status(paths, exact_path(paths, place)))
                .collect()
        })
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
    fn an_element_moved_at_a_fixed_position_leaves_the_other_positions_initialized() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let array = body.storage(MirStorageKind::Local);
        let moved = body.storage(MirStorageKind::Temporary);

        let (first, second) = (body.element(&array, 0), body.element(&array, 1));

        let entry = body.block();

        body.store(entry, &array, MirOperand::Copy(parameter));
        body.store(entry, &moved, MirOperand::Move(first.clone()));
        body.store(entry, &moved, MirOperand::Move(second.clone()));
        body.end(entry, RETURN);

        let unit = body.finish(entry);

        initialization_before_terminator(&unit, entry, |paths, state| {
            let any = paths
                .elements(exact_path(paths, &array))
                .expect("an array with named elements has a path for any element");

            assert_eq!(
                state.status(paths, exact_path(paths, &first)),
                InitializationStatus::Uninitialized
            );

            assert_eq!(
                state.status(paths, exact_path(paths, &second)),
                InitializationStatus::Uninitialized
            );

            // Some element is gone, but the elements the body doesn't name are still there.
            assert_eq!(state.status(paths, any), InitializationStatus::Partly);
        });
    }

    #[test]
    fn an_element_moved_at_a_run_time_index_may_be_any_element() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let index = body.storage(MirStorageKind::Parameter(1));
        let array = body.storage(MirStorageKind::Local);
        let moved = body.storage(MirStorageKind::Temporary);

        let (first, picked) = (body.element(&array, 0), body.index(&array, &index));

        let [entry, written] = [body.block(), body.block()];

        body.store(entry, &array, MirOperand::Copy(parameter.clone()));
        body.store(entry, &moved, MirOperand::Copy(first.clone()));
        body.store(entry, &moved, MirOperand::Move(picked.clone()));
        body.end(entry, goto(written));
        body.store(written, &array, MirOperand::Copy(parameter));
        body.end(written, RETURN);

        let unit = body.finish(entry);

        for (block, expected) in [
            (entry, InitializationStatus::Partly),
            (written, InitializationStatus::Initialized),
        ] {
            initialization_before_terminator(&unit, block, |paths, state| {
                let any = paths
                    .holding(picked.storage(), picked.projections())
                    .expect("an element at a run-time index has the path for any element");

                assert_eq!(paths.exact(picked.storage(), picked.projections()), None);
                assert_eq!(paths.elements(exact_path(paths, &array)), Some(any));

                // The moved element may be the first one.
                assert_eq!(state.status(paths, exact_path(paths, &first)), expected);
                assert_eq!(state.status(paths, any), expected);
            });
        }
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
