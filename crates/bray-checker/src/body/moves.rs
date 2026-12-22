use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::StorageAccessId;
use bray_ir::{MirBlockId, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirTerminatorKind, MirUnit};
use bray_symbols::TypeId;

use super::accesses::{BodyOwnership, RejectionOrigin, move_origin, source};
use super::cleanup::is_destructor_receiver;
use super::conflicts::reads;
use super::dataflow::{BodyLocation, ForwardResults};
use super::elaboration::candidate_runs;
use super::facts::BodyFacts;
use super::initialization::{InitializationAnalysis, InitializationState, InitializationStatus};
use super::loans::BodyLoans;
use super::paths::{MovePathId, MovePaths, PathReach, PathStep};

/// An access that needs a value where its place may hold none.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct MissingValue {
    /// The planned access.
    pub(super) access: StorageAccessId,
    /// What the access does to the place.
    pub(super) effect: MirPlaceEffect,
    /// The places where the missing value was moved away.
    pub(super) moves: Box<[Move]>,
}

/// A move out of a place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Move {
    pub(super) location: BodyLocation,
    pub(super) storage: MirStorageId,
    pub(super) projections: Box<[MirProjection]>,
}

/// A value with whole-value lifecycle behavior that may end without a part.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IncompleteEnd {
    /// A partial move that may leave the value without the part where it ends. Without such a move, the end itself.
    pub origin: RejectionOrigin,
    /// The type of the value.
    pub ty: TypeId,
}

/// One effect of a location on a place.
struct Effect {
    storage: MirStorageId,
    projections: Box<[MirProjection]>,
    effect: MirPlaceEffect,
}

/// Returns the access that the program planned for what a location does to a place.
pub(super) type PlannedAccess<'body> =
    dyn Fn(BodyLocation, MirStorageId, &[MirProjection]) -> Option<StorageAccessId> + 'body;

/// Finds every access that needs a value where its place may hold none.
///
/// Reading, moving, borrowing and changing a place need its whole value. A write needs no value in the place, but it
/// needs the references and owned indirections that lead to the place.
///
/// Lowering asks for some values itself, such as the report of a cleanup that didn't run on every path. `planned` returns
/// nothing for those, because lowering keeps track of them on its own.
pub(super) fn missing_values(
    unit: &MirUnit,
    facts: &BodyFacts,
    initialized: &ForwardResults<InitializationState>,
    planned: &PlannedAccess<'_>,
) -> Vec<MissingValue> {
    let analysis = InitializationAnalysis::new(unit, facts);
    let paths = facts.move_paths();
    let mut missing = Vec::new();

    let mut check = |location, position, state: &mut InitializationState, storage, projections: &[_], effect| {
        if let Some(path) = missing_value(paths, state, storage, projections, effect)
            && let Some(access) = planned(location, storage, projections)
        {
            missing.push(MissingValue {
                access,
                effect,
                moves: moves_of(unit, facts, location, position, state, path),
            });
        }

        analysis.apply(state, storage, projections, effect);
    };

    for block in facts.order() {
        let data = unit.block(*block).expect("an ordered block belongs to its body");
        let mut state = initialized.entry(*block).clone();

        for id in data.operations() {
            let operation = unit.operation(*id).expect("a block lists operations of its body");
            let mut position = 0;

            operation.kind().for_each_place_effect(|storage, projections, effect| {
                let location = BodyLocation::Operation(*id);

                check(location, position, &mut state, storage, projections, effect);
                position += 1;
            });
        }

        let location = BodyLocation::Terminator(*block);
        let terminator = data.terminator().kind();
        let mut position = 0;

        terminator.for_each_place_effect(|storage, projections, effect| {
            check(location, position, &mut state, storage, projections, effect);
            position += 1;
        });

        terminator.for_each_successor_edge(|successor| {
            let mut state = state.clone();

            // An edge acts after every other effect of its terminator.
            successor.for_each_place_effect(|storage, projections, effect| {
                check(location, position, &mut state, storage, projections, effect);
            });
        });
    }

    missing
}

/// Finds the values with whole-value lifecycle behavior that may end without a part. A value ends where its owner's
/// scope ends, on a normal exit, a return or a failing exit such as unwinding, and where an assignment replaces it.
/// `whole_lifecycle` says whether a type has such behavior. It is asked only about the types of values whose parts the
/// body names separately.
///
/// A use of such a value as a whole while it lacks a part is a use of a moved value. A destructor's receiver ends by its
/// parts, because its own lifecycle behavior is the destructor, but a part of it with such behavior still ends whole.
pub fn incomplete_ends(ownership: &BodyOwnership<'_>, whole_lifecycle: &dyn Fn(TypeId) -> bool) -> Vec<IncompleteEnd> {
    let BodyOwnership {
        unit, facts, loans: BodyLoans { initialized, .. }, ..
    } = ownership;

    let analysis = InitializationAnalysis::new(unit, facts);
    let paths = facts.move_paths();
    let mut found = Vec::new();

    for block in facts.order() {
        let runs = candidate_runs(unit, *block);

        if runs.is_empty() {
            continue;
        }

        initialized.replay(&analysis, unit, *block, |location, state| {
            for (_, run) in runs.iter().filter(|(_, run)| location == BodyLocation::Operation(run[0].0)) {
                for (_, place) in run {
                    let Some(path) = paths.holding(place.storage(), place.projections()) else {
                        continue;
                    };

                    let mut incomplete = Vec::new();

                    if is_destructor_receiver(unit, place) {
                        for part in paths.children(path) {
                            incomplete_paths(paths, state, *part, whole_lifecycle, &mut incomplete);
                        }
                    } else {
                        incomplete_paths(paths, state, path, whole_lifecycle, &mut incomplete);
                    }

                    for path in incomplete {
                        let mut origins = moves_of(unit, facts, location, 0, state, path)
                            .iter()
                            .filter(|moved| moves_part_of(paths, moved, path))
                            .filter_map(|moved| move_origin(unit, moved))
                            .collect::<Vec<_>>();

                        if origins.is_empty() {
                            let end =
                                source(unit, location).expect("the end of a value with lifecycle behavior has source");

                            origins.push(RejectionOrigin::Source(end));
                        }

                        for origin in origins {
                            let end = IncompleteEnd { origin, ty: paths.ty(path) };

                            if !found.contains(&end) {
                                found.push(end);
                            }
                        }
                    }
                }
            }
        });
    }

    found
}

/// Adds the outermost paths, `path` or paths inside it, whose value has whole-value lifecycle behavior and whose parts
/// may not hold a value on the same control-flow paths as the value itself.
fn incomplete_paths(
    paths: &MovePaths,
    state: &InitializationState,
    path: MovePathId,
    whole_lifecycle: &dyn Fn(TypeId) -> bool,
    found: &mut Vec<MovePathId>,
) {
    if state.holds_together(paths, path) {
        return;
    }

    if whole_lifecycle(paths.ty(path)) {
        found.push(path);

        return;
    }

    for part in paths.children(path) {
        incomplete_paths(paths, state, *part, whole_lifecycle, found);
    }
}

/// Whether a move takes a part out of the value of a path, rather than the whole value or a value around it.
fn moves_part_of(paths: &MovePaths, moved: &Move, path: MovePathId) -> bool {
    let (storage, projections) = paths.named(moved.storage, &moved.projections);

    let Some(mut around) = paths.holding(storage, &projections) else {
        return false;
    };

    while let Some(parent) = paths.parent(around) {
        if parent == path {
            return true;
        }

        around = parent;
    }

    false
}

/// Returns the path whose value an effect needs, when the path may not hold it.
fn missing_value(
    paths: &MovePaths,
    state: &InitializationState,
    storage: MirStorageId,
    projections: &[MirProjection],
    effect: MirPlaceEffect,
) -> Option<MovePathId> {
    let (storage, projections) = paths.named(storage, projections);

    let (path, tracked) = paths.leading_to(storage, &projections);

    if matches!(effect, MirPlaceEffect::End | MirPlaceEffect::Measure) {
        // The cleanup of a value ends only the parts that are left. The access to the elements of a slice comes right
        // after their number is read, and it needs the same value.
        return None;
    }

    if reads(effect) || tracked < projections.len() {
        return (state.status(paths, path) != InitializationStatus::Initialized).then_some(path);
    }

    // The write ends the search here unless it goes through an owned indirection, whose storage the owner must hold.
    let mut around = path;

    while let Some(parent) = paths.parent(around) {
        let owned = matches!(paths.step(around), Some(PathStep::Part(MirProjectionKind::OwnedTarget)));

        if owned && state.own_state(parent).1 {
            return Some(parent);
        }

        around = parent;
    }

    None
}

/// Finds the moves that may leave a path without its value at one effect of a location.
///
/// The search runs only for an access that is already known to miss its value. It walks back from the access along
/// every path, for each part that may hold nothing, until an effect replaces or empties that part.
fn moves_of(
    unit: &MirUnit,
    facts: &BodyFacts,
    location: BodyLocation,
    position: usize,
    state: &InitializationState,
    path: MovePathId,
) -> Box<[Move]> {
    let paths = facts.move_paths();
    let mut moves = BTreeMap::new();
    let mut parts = Vec::new();

    paths.for_each_in(path, |part| {
        if state.own_state(part).1 {
            parts.push(part);
        }
    });

    for part in parts {
        let mut around = vec![part];

        while let Some(parent) = paths.parent(*around.last().expect("the list starts with the part")) {
            around.push(parent);
        }

        let block = facts.block(location);
        let mut visited = BTreeSet::new();
        let mut pending = vec![(block, SearchStart::Before(location, position))];

        while let Some((block, from)) = pending.pop() {
            if !searches_past(unit, paths, &around, block, from, &mut moves) {
                continue;
            }

            for predecessor in facts.predecessors(block) {
                if visited.insert((*predecessor, block)) {
                    pending.push((*predecessor, SearchStart::EdgeTo(block)));
                }
            }
        }
    }

    moves.into_values().collect()
}

/// Where the search through a block starts.
#[derive(Clone, Copy)]
enum SearchStart {
    /// Before the effect with this position at a location of the block.
    Before(BodyLocation, usize),
    /// At the block's edges to another block.
    EdgeTo(MirBlockId),
}

/// Looks for the moves of a part in a block, from the last effect before `from` to the first, and returns whether the
/// search goes on before the block. `around` lists the part and every path around it.
fn searches_past(
    unit: &MirUnit,
    paths: &MovePaths,
    around: &[MovePathId],
    block: MirBlockId,
    from: SearchStart,
    moves: &mut BTreeMap<(BodyLocation, usize), Move>,
) -> bool {
    let data = unit.block(block).expect("a searched block belongs to its body");

    let locations = data
        .operations()
        .iter()
        .map(|operation| BodyLocation::Operation(*operation))
        .chain([BodyLocation::Terminator(block)])
        .collect::<Vec<_>>();

    let end = match from {
        SearchStart::Before(location, _) => {
            locations
                .iter()
                .position(|current| *current == location)
                .expect("the access lies in its block")
                + 1
        }
        SearchStart::EdgeTo(_) => locations.len(),
    };

    for location in locations[..end].iter().rev() {
        let mut effects = effects(unit, *location);

        if let (SearchStart::EdgeTo(successor), BodyLocation::Terminator(_)) = (from, *location) {
            effects.extend(edge_effects(data.terminator().kind(), successor));
        }

        let end = match from {
            SearchStart::Before(access, position) if access == *location => position.min(effects.len()),
            _ => effects.len(),
        };

        for (position, effect) in effects[..end].iter().enumerate().rev() {
            let empties = matches!(effect.effect, MirPlaceEffect::Move | MirPlaceEffect::End);

            if !empties && !matches!(effect.effect, MirPlaceEffect::Initialize | MirPlaceEffect::Assign) {
                continue;
            }

            let mut exactly = false;
            let mut reached = false;

            paths.reach(effect.storage, &effect.projections, |path, reach| {
                if around.contains(&path) {
                    reached = true;
                    exactly |= reach == PathReach::Exactly;
                }
            });

            if reached && effect.effect == MirPlaceEffect::Move {
                moves.entry((*location, position)).or_insert_with(|| Move {
                    location: *location,
                    storage: effect.storage,
                    projections: effect.projections.clone(),
                });
            }

            if exactly {
                return false;
            }
        }
    }

    true
}

/// Returns the effects of a location in order, without those of a terminator's edges.
fn effects(unit: &MirUnit, location: BodyLocation) -> Vec<Effect> {
    match location {
        BodyLocation::Operation(operation) => {
            let operation = unit.operation(operation).expect("a location lies in its body");

            collect(|visit| operation.kind().for_each_place_effect(visit))
        }
        BodyLocation::Terminator(block) => {
            let terminator: &MirTerminatorKind =
                unit.block(block).expect("a location lies in its body").terminator().kind();

            collect(|visit| terminator.for_each_place_effect(visit))
        }
    }
}

/// Returns the effects of a terminator's edges to one block.
fn edge_effects(terminator: &MirTerminatorKind, target: MirBlockId) -> Vec<Effect> {
    let mut effects = Vec::new();

    terminator.for_each_successor_edge(|successor| {
        if successor.target() == target {
            effects.extend(collect(|visit| successor.for_each_place_effect(visit)));
        }
    });

    effects
}

fn collect(visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect))) -> Vec<Effect> {
    let mut effects = Vec::new();

    visit(&mut |storage, projections, effect| {
        effects.push(Effect { storage, projections: projections.into(), effect });
    });

    effects
}
