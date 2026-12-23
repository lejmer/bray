use bray_ir::{MirOperand, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirUnit};

use crate::body::paths::PathStep;

pub(super) const fn takes(effect: MirPlaceEffect) -> bool {
    matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::End)
}

/// Returns the storage that holds an index, when nothing else is in it.
pub(super) fn index_storage(operand: &MirOperand) -> Option<MirStorageId> {
    match operand {
        MirOperand::Copy(place) if place.projections().is_empty() => Some(place.storage()),
        _ => None,
    }
}

/// Returns the storages that hold the indexes on the way to a place.
pub(super) fn indexes(projections: &[MirProjection]) -> impl Iterator<Item = MirStorageId> + '_ {
    projections.iter().filter_map(|projection| match projection.kind() {
        MirProjectionKind::Index(operand) => index_storage(operand),
        _ => None,
    })
}

/// Returns the steps to a place, or `None` when the place lies behind a dereference or a slice.
pub(super) fn steps(projections: &[MirProjection]) -> Option<Vec<PathStep>> {
    projections.iter().map(|projection| PathStep::of(projection.kind())).collect()
}

/// Returns whether two places of one storage may share a part.
pub(super) fn may_overlap(first: &[MirProjection], second: &[MirProjection]) -> bool {
    first.iter().zip(second).all(|(first, second)| {
        first.kind() == second.kind()
            || match (PathStep::of(first.kind()), PathStep::of(second.kind())) {
                (Some(first), Some(second)) => {
                    first.is_element()
                        && second.is_element()
                        && (first == PathStep::Elements || second == PathStep::Elements)
                }
                _ => true,
            }
    })
}

pub(super) fn for_each_effect(unit: &MirUnit, mut visit: impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)) {
    for block in unit.blocks() {
        for operation in block.operations() {
            unit.operation(*operation)
                .expect("a block lists operations of its body")
                .kind()
                .for_each_place_effect(&mut visit);
        }

        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(&mut visit);
        terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }
}
