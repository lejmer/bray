use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirBlockId, MirOperand, MirOperationKind, MirPlaceEffect, MirStorageId, MirStorageKind, MirTerminatorKind, MirUnit,
};

use super::accesses::BodyOwnership;
use super::dataflow::BodyLocation;
use super::initialization::{InitializationAnalysis, InitializationStatus};
use super::loans::BodyLoans;

/// A value that a frame keeps while it waits at a suspension after which it may continue on another thread.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct KeptValue {
    /// The block that suspends the frame.
    pub suspension: MirBlockId,
    /// The storage that may hold the value.
    pub storage: MirStorageId,
}

/// Finds the values that a body keeps across a suspension that doesn't require it to stay on one thread.
///
/// A value that came in through a parameter isn't one. The caller gave it, so the types of the declaration show it.
pub fn kept_values(ownership: &BodyOwnership<'_>) -> Vec<KeptValue> {
    let BodyOwnership {
        unit, facts, loans: BodyLoans { initialized, .. }, ..
    } = ownership;

    let Some(descriptor) = unit.frame_descriptor() else {
        return Vec::new();
    };

    let given = parameter_values(unit);
    let analysis = InitializationAnalysis::new(unit, facts);
    let paths = facts.move_paths();
    let mut kept = Vec::new();

    for block in facts.order() {
        let data = unit.block(*block).expect("an ordered block belongs to its body");

        let MirTerminatorKind::Suspend { resume_state, .. } = data.terminator().kind() else {
            continue;
        };

        let state = descriptor
            .states()
            .iter()
            .find(|state| state.state() == *resume_state)
            .unwrap_or_else(|| panic!("{block:?} suspends into state {resume_state:?} of its frame"));

        if state.retention().stays_on_one_thread() {
            continue;
        }

        initialized.replay(&analysis, unit, *block, |location, state| {
            if location != BodyLocation::Terminator(*block) {
                return;
            }

            for (storage, data) in unit.storages_with_ids() {
                if matches!(data.kind(), MirStorageKind::Local | MirStorageKind::Temporary)
                    && !given.contains(&storage)
                    && state.status(paths, paths.root(storage)) != InitializationStatus::Uninitialized
                {
                    kept.push(KeptValue { suspension: *block, storage });
                }
            }
        });
    }

    kept
}

/// Returns the storages that only ever hold a value that came in through a parameter: a parameter, or a storage whose
/// every value is moved, copied or borrowed out of such a storage.
fn parameter_values(unit: &MirUnit) -> HashSet<MirStorageId> {
    let borrows = unit
        .operations_with_ids()
        .filter_map(|(_, operation)| match (operation.kind(), operation.result()) {
            (MirOperationKind::Borrow { place, .. }, Some(value)) => Some((value, place.storage())),
            _ => None,
        })
        .collect::<HashMap<_, _>>();

    // Where each storage gets its values from. `None` stands for any other value.
    let mut sources = HashMap::<MirStorageId, Vec<Option<MirStorageId>>>::new();

    let mut add = |storage, source| sources.entry(storage).or_default().push(source);

    for (_, operation) in unit.operations_with_ids() {
        if let MirOperationKind::Store { destination, value, .. } = operation.kind()
            && destination.projections().is_empty()
        {
            let source = match value {
                MirOperand::Move(place) | MirOperand::Copy(place) => Some(place.storage()),
                MirOperand::Value(value) => borrows.get(value).copied(),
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

    let mut given = unit
        .storages_with_ids()
        .filter(|(_, data)| matches!(data.kind(), MirStorageKind::Parameter(_)))
        .map(|(storage, _)| storage)
        .collect::<HashSet<_>>();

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
