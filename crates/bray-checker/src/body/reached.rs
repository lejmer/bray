use bray_ir::{
    MirBlockId, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId,
    MirUnit,
};
use bray_symbols::BorrowKind;

use super::apart::{Overlap, overlap_by_shape};
use super::conflicts::{Point, for_each_indexed_successor};
use super::dataflow::{BodyLocation, solve_backward};
use super::facts::BodyFacts;
use super::liveness::{LivenessAnalysis, LivenessState};
use super::loans::Loans;

/// A pointer that lowering made to reach a place behind a box or a reference.
///
/// The body evaluates such a place before it uses it, and other code of the body can run in between. The pointer stands
/// for the place only as long as the box or the reference on the way to it stays.
pub(super) struct ReachedPlace {
    pub(super) pointer: MirStorageId,
    /// The store that keeps the pointer.
    pub(super) made: MirOperationId,
    pub(super) storage: MirStorageId,
    projections: Box<[MirProjection]>,
}

/// A change of what leads to a place that the body still uses.
pub(super) struct ReplacedOwner {
    pub(super) location: BodyLocation,
    pub(super) storage: MirStorageId,
    pub(super) projections: Box<[MirProjection]>,
    pub(super) effect: MirPlaceEffect,
    /// The store that keeps the pointer to the place.
    pub(super) made: MirOperationId,
    pub(super) unknown_elements: bool,
}

impl ReachedPlace {
    /// Returns the pointer that an operation keeps, when it leads through a box or a reference.
    pub(super) fn of(
        unit: &MirUnit,
        facts: &BodyFacts,
        id: MirOperationId,
        operation: &MirOperationKind,
    ) -> Option<Self> {
        let MirOperationKind::Store { destination, .. } = operation else {
            return None;
        };

        let pointer = destination.storage();
        let target = unit.storage(pointer).expect("a stored place belongs to its body").addresses()?;

        if !destination.projections().is_empty() {
            return None;
        }

        let (storage, projections) = facts.move_paths().named(target.storage(), target.projections());

        leads_further(&projections).then(|| Self {
            pointer,
            made: id,
            storage,
            projections: projections.into(),
        })
    }

    /// Returns how a place overlaps what leads to this one, or `Apart` when this one doesn't depend on it.
    pub(super) fn overlap_of_owner(&self, storage: MirStorageId, projections: &[MirProjection]) -> Overlap {
        let is_owner = self.storage == storage && self.projections.get(projections.len()..).is_some_and(leads_further);

        if is_owner {
            overlap_by_shape(&self.projections, projections)
        } else {
            Overlap::Apart
        }
    }
}

/// Returns whether projections step through a box or a reference, so what they reach isn't part of the first storage.
fn leads_further(projections: &[MirProjection]) -> bool {
    projections.iter().any(|projection| {
        matches!(
            projection.kind(),
            MirProjectionKind::Dereference | MirProjectionKind::OwnedTarget
        )
    })
}

/// Finds the changes of a box or a reference on the way to a place that the body reached before and uses after.
pub(super) fn replaced_owners(unit: &MirUnit, facts: &BodyFacts, loans: &Loans<'_>) -> Vec<ReplacedOwner> {
    let reached = unit
        .operations_with_ids()
        .filter_map(|(id, operation)| ReachedPlace::of(unit, facts, id, operation.kind()))
        .collect::<Vec<_>>();

    if reached.is_empty() {
        return Vec::new();
    }

    // A pointer needs no cleanup, so its end reads nothing.
    let analysis = LivenessAnalysis::new(unit, loans, &|_| false);
    let mut live = None;
    let mut replaced = Vec::new();

    for block in facts.order() {
        let changes = owner_changes(unit, facts, loans, &reached, *block);

        if changes.is_empty() {
            continue;
        }

        let live = live.get_or_insert_with(|| solve_backward(unit, facts, &analysis));
        let mut used = vec![false; changes.len()];

        let mut decide = |point, state: &LivenessState| {
            for (used, change) in used.iter_mut().zip(&changes).filter(|(_, change)| change.after == point) {
                *used = state.is_storage_live(change.pointer);
            }
        };

        let data = unit.block(*block).expect("an ordered block belongs to its body");

        for_each_indexed_successor(data.terminator().kind(), |edge, successor| {
            decide(Point::Edge(edge), live.entry(successor.target()));
        });

        let mut remaining = data.operations().len() + 1;

        live.replay(&analysis, unit, facts, *block, |_, state| {
            remaining -= 1;

            decide(Point::Before(remaining), state);
        });

        let used = changes.into_iter().zip(used).filter(|(_, used)| *used);

        replaced.extend(used.map(|(change, _)| change.replaced));
    }

    replaced
}

/// A change of what leads to the place that a pointer stands for.
struct OwnerChange {
    pointer: MirStorageId,
    /// The point right after the change, where the pointer must not be needed any more.
    after: Point,
    replaced: ReplacedOwner,
}

/// Finds what a block changes on the way to one of the reached places.
fn owner_changes(
    unit: &MirUnit,
    facts: &BodyFacts,
    loans: &Loans<'_>,
    reached: &[ReachedPlace],
    block: MirBlockId,
) -> Vec<OwnerChange> {
    let mut changes = Vec::new();

    let mut add = |location, after, storage, projections: &[MirProjection], effect| {
        // A place whose owner was moved away is missing its value already.
        if !matches!(
            effect,
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign | MirPlaceEffect::Borrow(BorrowKind::Mutable)
        ) {
            return;
        }

        let (named, inside) = facts.move_paths().named(storage, projections);

        for place in reached {
            let overlap = place.overlap_of_owner(named, &inside);

            if overlap != Overlap::Apart {
                changes.push(OwnerChange {
                    pointer: place.pointer,
                    after,
                    replaced: ReplacedOwner {
                        location,
                        storage,
                        projections: projections.into(),
                        effect,
                        made: place.made,
                        unknown_elements: overlap == Overlap::UnknownElements,
                    },
                });
            }
        }
    };

    let data = unit.block(block).expect("an ordered block belongs to its body");

    for (index, id) in data.operations().iter().enumerate() {
        let operation = unit.operation(*id).expect("a block lists operations of its body");
        let creates_loan = operation.result().is_some_and(|result| loans.created_by(result).is_some());

        operation.kind().for_each_place_effect(|storage, projections, effect| {
            // A borrow that lowering makes to reach a place replaces nothing.
            if creates_loan || !matches!(effect, MirPlaceEffect::Borrow(_)) {
                let after = Point::Before(index + 1);

                add(BodyLocation::Operation(*id), after, storage, projections, effect);
            }
        });
    }

    for_each_indexed_successor(data.terminator().kind(), |edge, successor| {
        successor.for_each_place_effect(|storage, projections, effect| {
            add(BodyLocation::Terminator(block), Point::Edge(edge), storage, projections, effect);
        });
    });

    changes
}
