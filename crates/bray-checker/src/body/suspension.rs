use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirFrameInitializer, MirOperand, MirOperationId, MirOperationKind,
    MirStorageId, MirStorageKind, MirSuspensionKind, MirTerminatorKind, MirUnit, MirValueId,
};

use super::accesses::BodyOwnership;
use super::dataflow::BodyLocation;
use super::derived::derived_values;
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

/// Returns the operation that makes the frame which a body awaits, by the block where the body goes on after it, when
/// only that operation can have made it.
pub(in crate::body) fn awaited_frames(unit: &MirUnit) -> HashMap<MirBlockId, MirOperationId> {
    let mut frames = None;
    let mut awaited = HashMap::new();

    for (block, data) in unit.blocks_with_ids() {
        let MirTerminatorKind::Suspend { kind: MirSuspensionKind::Awaited, resume, .. } = data.terminator().kind()
        else {
            continue;
        };

        let frames = frames.get_or_insert_with(|| FrameCalls::new(unit));

        if let Some(frame) = frames.awaited(unit, block) {
            awaited.insert(resume.target(), frame);
        }
    }

    awaited
}

/// The operations that make the frames of a body, found through the values and storages that hold each frame.
struct FrameCalls<'unit> {
    /// The operation that makes each frame value, and the call that the frame makes.
    made: HashMap<MirValueId, (MirOperationId, &'unit MirCall)>,
    /// The values that are stored into each whole storage.
    stored: HashMap<MirStorageId, Vec<&'unit MirOperand>>,
}

impl<'unit> FrameCalls<'unit> {
    fn new(unit: &'unit MirUnit) -> Self {
        let mut made = HashMap::new();
        let mut stored = HashMap::<_, Vec<_>>::new();

        for (id, operation) in unit.operations_with_ids() {
            match (operation.kind(), operation.result()) {
                (
                    MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                        initializer: MirFrameInitializer::Callable(call),
                        ..
                    }),
                    Some(frame),
                ) => {
                    made.insert(frame, (id, call));
                }
                (MirOperationKind::Store { destination, value, .. }, _) if destination.projections().is_empty() => {
                    stored.entry(destination.storage()).or_default().push(value);
                }
                _ => {}
            }
        }

        Self { made, stored }
    }

    /// Returns the operation that made a frame and its call, when only that operation can have made it. The frame
    /// can pass through whole storages that are each written once, such as a temporary and then a local.
    fn of(&self, frame: &MirOperand) -> Option<(MirOperationId, &'unit MirCall)> {
        let mut frame = frame;
        let mut passed = 0;

        loop {
            match frame {
                MirOperand::Value(frame) => return self.made.get(frame).copied(),
                MirOperand::Move(place) if place.projections().is_empty() && passed < self.stored.len() => {
                    frame = match self.stored.get(&place.storage())?[..] {
                        [value] => value,
                        _ => return None,
                    };

                    passed += 1;
                }
                _ => return None,
            }
        }
    }

    /// Returns the operation that made the frame which a block awaits and its call.
    fn awaited_call(&self, unit: &MirUnit, block: MirBlockId) -> Option<(MirOperationId, &'unit MirCall)> {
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

        self.of(frame?)
    }

    /// Returns the operation that made the frame which a block awaits.
    fn awaited(&self, unit: &MirUnit, block: MirBlockId) -> Option<MirOperationId> {
        self.awaited_call(unit, block).map(|(operation, _)| operation)
    }

    /// Returns the storages whose values the body moved into the call that made the frame which a block awaits.
    fn moved_into(&self, unit: &MirUnit, block: MirBlockId) -> Vec<MirStorageId> {
        let Some((_, call)) = self.awaited_call(unit, block) else {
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
    let parameters = unit
        .storages_with_ids()
        .filter(|(_, data)| matches!(data.kind(), MirStorageKind::Parameter(_)))
        .map(|(storage, _)| storage);

    derived_values(unit, parameters.collect(), |_| true, |_, _| None)
}
