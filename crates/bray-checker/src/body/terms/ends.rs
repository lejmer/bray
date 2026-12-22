//! What the end of a value may change.

use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirAsyncOperation, MirCallTarget, MirCleanupPhase, MirFrameInitializer, MirOperand, MirOperationKind,
    MirPlaceEffect, MirProjection, MirStorageId, MirStorageKind, MirUnit, MirValueId,
};
use bray_symbols::BorrowKind;

use crate::body::loans::{EndChanges, Loans};

/// Returns what the end of a value that an operation runs may change.
pub(super) fn changes_at_end(
    loans: &Loans<'_>,
    futures: &HashMap<MirStorageId, EndChanges>,
    operation: &MirOperationKind,
) -> Option<EndChanges> {
    match operation {
        // A request to cancel doesn't wait for the task, so the task still holds what it borrows.
        MirOperationKind::Cleanup {
            phase: MirCleanupPhase::LifecycleResolution, place, ..
        }
        | MirOperationKind::Destroy { place, .. } => match futures.get(&place.storage()) {
            Some(changes) if place.projections().is_empty() => Some(*changes),
            _ => Some((loans.rules.end_changes)(place.ty())),
        },
        _ => None,
    }
}

/// Where a storage gets a future from.
enum FutureSource {
    /// An operation of the body makes it, and its end may change this.
    Made(EndChanges),
    /// It moves out of another storage.
    Storage(MirStorageId),
}

/// Returns what the end of each storage may change that holds only futures which the body makes. Ending a future that
/// never started doesn't run its body. It ends the arguments that the future holds, which the body knows only for the
/// futures that it makes itself.
pub(super) fn made_futures(unit: &MirUnit, loans: &Loans<'_>) -> HashMap<MirStorageId, EndChanges> {
    let made = unit
        .operations()
        .iter()
        .filter_map(|operation| {
            let MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) = operation.kind()
            else {
                return None;
            };

            if matches!(call.target(), MirCallTarget::Lifecycle { .. }) {
                return None;
            }

            let changes = call
                .arguments()
                .iter()
                .map(|argument| {
                    let ty = unit.operand_type(argument.value()).expect("a captured argument has a type");

                    (loans.rules.end_changes)(ty)
                })
                .max()
                .unwrap_or(EndChanges::Nothing);

            Some((operation.result()?, changes))
        })
        .collect::<HashMap<MirValueId, EndChanges>>();

    if made.is_empty() {
        return HashMap::new();
    }

    let mut sources = HashMap::<MirStorageId, Vec<FutureSource>>::new();

    let mut unknown = unit
        .storages_with_ids()
        .filter(|(_, storage)| !matches!(storage.kind(), MirStorageKind::Local | MirStorageKind::Temporary))
        .map(|(id, _)| id)
        .collect::<HashSet<_>>();

    // Only a store of a whole future may put one into the storage. A cleanup puts no other value into what it cleans up.
    let mut add_writes =
        |allowed: Option<MirStorageId>, storage: MirStorageId, projections: &[MirProjection], effect| {
            let only_uses = matches!(
                effect,
                MirPlaceEffect::Read
                    | MirPlaceEffect::Measure
                    | MirPlaceEffect::Move
                    | MirPlaceEffect::End
                    | MirPlaceEffect::Borrow(BorrowKind::Shared)
            );

            if !only_uses && (allowed != Some(storage) || !projections.is_empty()) {
                unknown.insert(storage);
            }
        };

    for operation in unit.operations() {
        let allowed = match operation.kind() {
            MirOperationKind::Cleanup { place, .. } => Some(place.storage()),
            MirOperationKind::Store { destination, value, .. } if destination.projections().is_empty() => {
                let source = match value {
                    MirOperand::Value(value) => made.get(value).copied().map(FutureSource::Made),
                    MirOperand::Move(place) if place.projections().is_empty() => {
                        Some(FutureSource::Storage(place.storage()))
                    }
                    _ => None,
                };

                match source {
                    Some(source) => sources.entry(destination.storage()).or_default().push(source),
                    None => add_writes(None, destination.storage(), &[], MirPlaceEffect::Assign),
                }

                Some(destination.storage())
            }
            _ => None,
        };

        operation
            .kind()
            .for_each_place_effect(|storage, projections, effect| add_writes(allowed, storage, projections, effect));
    }

    for block in unit.blocks() {
        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(|storage, projections, effect| add_writes(None, storage, projections, effect));

        terminator.for_each_successor_edge(|edge| {
            edge.for_each_place_effect(|storage, projections, effect| add_writes(None, storage, projections, effect));
        });
    }

    // A storage that a future moves into from another holds what that one holds.
    let mut found = HashMap::new();
    let mut changed = true;

    while changed {
        changed = false;

        for (storage, sources) in &sources {
            if unknown.contains(storage) {
                continue;
            }

            let mut most = Some(EndChanges::Nothing);

            for source in sources {
                let changes = match source {
                    FutureSource::Made(changes) => Some(*changes),
                    FutureSource::Storage(other) if unknown.contains(other) => None,
                    FutureSource::Storage(other) => Some(found.get(other).copied().unwrap_or(EndChanges::Nothing)),
                };

                most = most.zip(changes).map(|(most, changes)| most.max(changes));
            }

            match most {
                None => {
                    unknown.insert(*storage);
                    changed = true;
                }
                Some(most) => changed |= found.insert(*storage, most) != Some(most),
            }
        }
    }

    found.retain(|storage, _| !unknown.contains(storage));

    found
}
