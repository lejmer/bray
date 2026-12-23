use std::collections::{HashMap, HashSet};

use bray_ir::{MirOperand, MirOperationKind, MirPlace, MirPlaceEffect, MirStorageId, MirUnit, MirValueId};

/// Returns `roots` with the storages whose every value is moved, copied or borrowed out of one of them. A move or a copy
/// counts when `follows` accepts its place. `produced` says out of which storage another operation's result comes, given
/// the storages that borrowed values come out of.
pub(super) fn derived_values(
    unit: &MirUnit,
    roots: HashSet<MirStorageId>,
    follows: impl Fn(&MirPlace) -> bool,
    produced: impl Fn(&MirOperationKind, &HashMap<MirValueId, MirStorageId>) -> Option<MirStorageId>,
) -> HashSet<MirStorageId> {
    let mut origins = unit
        .operations_with_ids()
        .filter_map(|(_, operation)| match (operation.kind(), operation.result()) {
            (MirOperationKind::Borrow { place, .. }, Some(value)) => Some((value, place.storage())),
            _ => None,
        })
        .collect::<HashMap<_, _>>();

    let others = unit
        .operations_with_ids()
        .filter_map(|(_, operation)| Some((operation.result()?, produced(operation.kind(), &origins)?)))
        .collect::<Vec<_>>();

    origins.extend(others);

    // Where each storage gets its values from. `None` stands for any other value.
    let mut sources = HashMap::<MirStorageId, Vec<Option<MirStorageId>>>::new();

    let mut add = |storage, source| sources.entry(storage).or_default().push(source);

    for (_, operation) in unit.operations_with_ids() {
        if let MirOperationKind::Store { destination, value, .. } = operation.kind()
            && destination.projections().is_empty()
        {
            let source = match value {
                MirOperand::Move(place) | MirOperand::Copy(place) => follows(place).then_some(place.storage()),
                MirOperand::Value(value) => origins.get(value).copied(),
                _ => None,
            };

            add(destination.storage(), source);

            continue;
        }

        operation.kind().for_each_place_effect(|storage, _, effect| {
            if matches!(effect, MirPlaceEffect::Initialize | MirPlaceEffect::Assign) {
                add(storage, None);
            }
        });
    }

    for (_, block) in unit.blocks_with_ids() {
        block.terminator().kind().for_each_place_effect(|storage, _, effect| {
            if matches!(effect, MirPlaceEffect::Initialize | MirPlaceEffect::Assign) {
                add(storage, None);
            }
        });
    }

    let mut given = roots;

    loop {
        let found = sources
            .iter()
            .filter(|(storage, from)| {
                !given.contains(*storage)
                    && from.iter().all(|source| source.is_some_and(|source| given.contains(&source)))
            })
            .map(|(storage, _)| *storage)
            .collect::<Vec<_>>();

        if found.is_empty() {
            return given;
        }

        given.extend(found);
    }
}
