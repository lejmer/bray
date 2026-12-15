use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirFrameInitializer, MirOperand, MirOperationKind, MirPlaceEffect,
    MirStorageId, MirStorageKind, MirSuspensionKind, MirTerminatorKind, MirUnit, MirValueId,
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
/// A value that the body moved into the call that it awaits is one too, because that call runs on the thread that
/// continues the body. A value that came in through a parameter isn't one. The caller gave it, so the types of the
/// declaration show it.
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
    let mut frames = None;

    for block in facts.order() {
        let data = unit.block(*block).expect("an ordered block belongs to its body");

        let MirTerminatorKind::Suspend { kind, resume_state, .. } = data.terminator().kind() else {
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

        if *kind == MirSuspensionKind::Awaited {
            let frames = frames.get_or_insert_with(|| FrameCalls::new(unit));

            for storage in frames.moved_into(unit, *block) {
                if !given.contains(&storage) {
                    kept.push(KeptValue { suspension: *block, storage });
                }
            }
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

/// The calls that make the frames of a body, found through the values and storages that hold each frame.
struct FrameCalls<'unit> {
    /// The call that makes each frame value.
    made: HashMap<MirValueId, &'unit MirCall>,
    /// The values that are stored into each whole storage.
    stored: HashMap<MirStorageId, Vec<&'unit MirOperand>>,
}

impl<'unit> FrameCalls<'unit> {
    fn new(unit: &'unit MirUnit) -> Self {
        let mut made = HashMap::new();
        let mut stored = HashMap::<_, Vec<_>>::new();

        for (_, operation) in unit.operations_with_ids() {
            match (operation.kind(), operation.result()) {
                (
                    MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                        initializer: MirFrameInitializer::Callable(call),
                        ..
                    }),
                    Some(frame),
                ) => {
                    made.insert(frame, call);
                }
                (MirOperationKind::Store { destination, value, .. }, _) if destination.projections().is_empty() => {
                    stored.entry(destination.storage()).or_default().push(value);
                }
                _ => {}
            }
        }

        Self { made, stored }
    }

    /// Returns the call that made a frame, when only that call can have made it.
    fn of(&self, frame: &MirOperand) -> Option<&'unit MirCall> {
        let frame = match frame {
            MirOperand::Value(frame) => frame,
            MirOperand::Move(place) if place.projections().is_empty() => match self.stored.get(&place.storage())?[..] {
                [MirOperand::Value(frame)] => frame,
                _ => return None,
            },
            _ => return None,
        };

        self.made.get(frame).copied()
    }

    /// Returns the storages whose values the body moved into the call that made the frame which a block awaits.
    fn moved_into(&self, unit: &MirUnit, block: MirBlockId) -> Vec<MirStorageId> {
        let data = unit.block(block).expect("an awaiting block belongs to its body");

        let frame = data.operations().iter().rev().find_map(|operation| {
            match unit
                .operation(*operation)
                .expect("a block's operation belongs to its body")
                .kind()
            {
                MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame { frame, .. }) => Some(frame),
                _ => None,
            }
        });

        let Some(call) = frame.and_then(|frame| self.of(frame)) else {
            return Vec::new();
        };

        call.arguments()
            .iter()
            .filter_map(|argument| match argument.value() {
                MirOperand::Move(place) => Some(place.storage()),
                _ => None,
            })
            .filter(|storage| {
                let data = unit.storage(*storage).expect("a moved storage belongs to its body");

                matches!(data.kind(), MirStorageKind::Local | MirStorageKind::Temporary)
            })
            .collect()
    }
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
