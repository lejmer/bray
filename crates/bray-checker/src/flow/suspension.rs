use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirFrameInitializer, MirOperand, MirOperationId, MirOperationKind,
    MirProjectionKind, MirRunResultVariants, MirStorageId, MirStorageKind, MirSuspensionKind, MirTerminatorKind,
    MirUnit, MirValueId,
};
use bray_symbols::{UnionPayloadFieldSymbolId, UnionVariantSymbolId};

use super::accesses::BodyOwnership;
use super::dataflow::{BodyLocation, solve_backward};
use super::dense::DenseSet;
use super::derived::derived_values;
use super::facts::BodyFacts;
use super::initialization::{InitializationAnalysis, InitializationStatus};
use super::liveness::LivenessAnalysis;
use super::loans::{BodyLoans, LoanAnalysis, LoanOrigin};

/// A value that a frame keeps while it waits at a suspension after which it may continue on another thread.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct KeptValue {
    /// The block that suspends the frame.
    pub suspension: MirBlockId,
    /// The storage that may hold the value, or the static of the current thread that the body still borrows.
    pub storage: MirStorageId,
    /// The operation that takes the borrow of the static.
    pub borrow: Option<MirOperationId>,
}

/// Finds the values that a body keeps across a suspension that doesn't require it to stay on one thread, and the statics
/// of the current thread that it still borrows there.
///
/// A value that the body moved into the call that it awaits is one too, because that call runs on the thread that
/// continues the body. A value that came in through a parameter isn't one. The caller gave it, so the types of the
/// declaration show it. A storage that can hold a borrow keeps it only while the borrow is active, which is while the
/// body still uses or ends the storage after the suspension. What the body lends to a computation that it awaits, or to
/// a task that still runs, stays borrowed as well.
pub fn kept_values(ownership: &BodyOwnership<'_>) -> Vec<KeptValue> {
    let BodyOwnership {
        unit,
        facts,
        loans: BodyLoans { loans, held, initialized },
        ..
    } = ownership;

    let Some(descriptor) = unit.frame_descriptor() else {
        return Vec::new();
    };

    let given = parameter_values(unit);
    let analysis = InitializationAnalysis::new(unit, facts);
    let paths = facts.move_paths();
    let liveness = LivenessAnalysis::new(unit, loans, &|_| true);
    let live = solve_backward(unit, facts, &liveness);
    let borrows = LoanAnalysis::new(unit, facts, loans);
    let borrows_thread_statics = loans.ids().any(|loan| loans.stays_on_thread(loan));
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
                    kept.push(KeptValue { suspension: *block, storage, borrow: None });
                }
            }
        }

        let mut active = None;

        live.replay(&liveness, unit, facts, *block, |location, state| {
            if location == BodyLocation::Terminator(*block) {
                active = Some(state.clone());
            }
        });

        let active = active.expect("a suspending block has a terminator");

        if borrows_thread_statics {
            let awaited = FrameCalls::awaited_composition(unit, *block);
            let mut borrowed = DenseSet::empty(loans.len());

            held.replay(&borrows, unit, *block, |location, state| match location {
                BodyLocation::Operation(operation) => {
                    if let Some((_, frame)) = awaited.filter(|(composition, _)| *composition == operation) {
                        borrowed.union_with(&borrows.operand(state, frame));
                        state.close_over_referents(loans, &mut borrowed);
                    }
                }
                BodyLocation::Terminator(_) => {
                    state.add_active_loans(loans, |holder| active.is_live(&holder), &mut borrowed);
                    state.close_over_referents(loans, &mut borrowed);
                }
            });

            for loan in borrowed.iter().filter(|loan| loans.stays_on_thread(*loan)) {
                let storage = loans.loan(loan).place().storage();

                let borrow = match loans.loan(loan).origin() {
                    LoanOrigin::Borrow(operation) => Some(operation),
                    _ => first_use(unit, facts, storage),
                };

                kept.push(KeptValue { suspension: *block, storage, borrow });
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
                    && (!loans.can_hold(storage, &[]) || active.is_storage_live(storage))
                {
                    kept.push(KeptValue { suspension: *block, storage, borrow: None });
                }
            }
        });
    }

    kept
}

/// Returns the operation that makes the frame which a body awaits, by the block where the body goes on after it, when
/// only that operation can have made it.
pub(in crate::flow) fn awaited_frames(unit: &MirUnit) -> HashMap<MirBlockId, MirOperationId> {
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

/// A call whose frame runs in a task that the body observes.
#[derive(Clone, Copy, Debug)]
pub(in crate::flow) struct ObservedTask {
    /// The operation that makes the frame that the task runs.
    pub(in crate::flow) call: MirOperationId,
    /// The variant of the observed run result that says the call completed.
    pub(in crate::flow) completed: UnionVariantSymbolId,
    /// The payload field of that variant that holds the result of the call, when the body reads it.
    pub(in crate::flow) result: Option<UnionPayloadFieldSymbolId>,
}

/// Finds the calls whose tasks the body observes, by the block where the body goes on after it awaits the observation.
/// The task can pass through whole storages that are each written once, so tasks from different calls don't merge.
pub(in crate::flow) fn observed_tasks(unit: &MirUnit) -> HashMap<MirBlockId, ObservedTask> {
    let mut frames = None;
    let mut observed = HashMap::new();

    for (block, data) in unit.blocks_with_ids() {
        let MirTerminatorKind::Suspend { kind: MirSuspensionKind::Awaited, resume, .. } = data.terminator().kind()
        else {
            continue;
        };

        let frames = frames.get_or_insert_with(|| FrameCalls::new(unit));

        if let Some((call, variants)) = frames.observed(unit, block) {
            observed.insert(resume.target(), (call, variants.completed()));
        }
    }

    if observed.is_empty() {
        return HashMap::new();
    }

    let mut payloads = HashMap::new();

    for (_, operation) in unit.operations_with_ids() {
        operation.kind().for_each_place_effect(|_, projections, _| {
            for projection in projections {
                if let MirProjectionKind::ActiveUnionPayloadField { variant, field } = projection.kind() {
                    payloads.insert(*variant, *field);
                }
            }
        });
    }

    observed
        .into_iter()
        .map(|(block, (call, completed))| {
            let result = payloads.get(&completed).copied();

            (block, ObservedTask { call, completed, result })
        })
        .collect()
}

/// The operations that make the frames of a body, found through the values and storages that hold each frame.
struct FrameCalls<'unit> {
    /// The operation that makes each frame value, and the call that the frame makes.
    made: HashMap<MirValueId, (MirOperationId, &'unit MirCall)>,
    /// The frame that each started task runs.
    started: HashMap<MirValueId, &'unit MirOperand>,
    /// The task that each observation frame observes, and the variants of its run result.
    observations: HashMap<MirValueId, (&'unit MirOperand, MirRunResultVariants)>,
    /// The values that are stored into each whole storage.
    stored: HashMap<MirStorageId, Vec<&'unit MirOperand>>,
    /// The values that the edges into a block bring to each of its parameters.
    brought: HashMap<MirValueId, Vec<&'unit MirOperand>>,
}

impl<'unit> FrameCalls<'unit> {
    fn new(unit: &'unit MirUnit) -> Self {
        let mut made = HashMap::new();
        let mut started = HashMap::new();
        let mut observations = HashMap::new();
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
                    made.insert(frame, (id, call.as_ref()));
                }
                (
                    MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                        initializer: MirFrameInitializer::TaskObservation { task, variants, .. },
                        ..
                    }),
                    Some(frame),
                ) => {
                    observations.insert(frame, (task, *variants));
                }
                (MirOperationKind::Async(MirAsyncOperation::StartTask { value, .. }), Some(task)) => {
                    started.insert(task, value);
                }
                (MirOperationKind::Store { destination, value, .. }, _) if destination.projections().is_empty() => {
                    stored.entry(destination.storage()).or_default().push(value);
                }
                _ => {}
            }
        }

        let mut brought = HashMap::<_, Vec<_>>::new();

        for (_, data) in unit.blocks_with_ids() {
            data.terminator().kind().for_each_edge(|edge| {
                let target = unit.block(edge.target()).expect("an edge leads to a block of its body");

                for (parameter, argument) in target.parameters().iter().zip(edge.arguments()) {
                    brought.entry(*parameter).or_default().push(argument);
                }
            });
        }

        Self { made, started, observations, stored, brought }
    }

    /// Returns the value that an operand moves, when only that value can be there. The value can pass through whole
    /// storages that are each written once, such as a temporary and then a local, and through block parameters that
    /// every edge gives the same value.
    fn value_of(&self, operand: &MirOperand) -> Option<MirValueId> {
        self.value_within(operand, self.stored.len() + self.brought.len())
    }

    /// Returns the value that an operand moves, passing through at most `steps` storages and block parameters.
    fn value_within(&self, operand: &MirOperand, steps: usize) -> Option<MirValueId> {
        let steps = steps.checked_sub(1)?;

        match operand {
            MirOperand::Value(value) => match self.brought.get(value) {
                Some(brought) => {
                    let mut values = brought.iter().map(|operand| self.value_within(operand, steps));
                    let first = values.next()??;

                    values.all(|value| value == Some(first)).then_some(first)
                }
                None => Some(*value),
            },
            MirOperand::Move(place) if place.projections().is_empty() => match self.stored.get(&place.storage())?[..] {
                [value] => self.value_within(value, steps),
                _ => None,
            },
            _ => None,
        }
    }

    /// Returns the operation that made a frame and its call, when only that operation can have made it.
    fn of(&self, frame: &MirOperand) -> Option<(MirOperationId, &'unit MirCall)> {
        self.made.get(&self.value_of(frame)?).copied()
    }

    /// Returns the frame that a block awaits.
    fn awaited_frame(unit: &'unit MirUnit, block: MirBlockId) -> Option<&'unit MirOperand> {
        Self::awaited_composition(unit, block).map(|(_, frame)| frame)
    }

    /// Returns the operation that starts to await a frame in a block, and that frame.
    fn awaited_composition(unit: &'unit MirUnit, block: MirBlockId) -> Option<(MirOperationId, &'unit MirOperand)> {
        let data = unit.block(block).expect("an awaiting block belongs to its body");

        data.operations().iter().rev().find_map(|operation| {
            match unit
                .operation(*operation)
                .expect("a block's operation belongs to its body")
                .kind()
            {
                MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame { frame, .. }) => {
                    Some((*operation, frame))
                }
                _ => None,
            }
        })
    }

    /// Returns the operation that made the frame which a block awaits and its call.
    fn awaited_call(&self, unit: &'unit MirUnit, block: MirBlockId) -> Option<(MirOperationId, &'unit MirCall)> {
        self.of(Self::awaited_frame(unit, block)?)
    }

    /// Returns the operation that made the frame of the task whose observation a block awaits, and the variants of the
    /// task's run result.
    fn observed(&self, unit: &'unit MirUnit, block: MirBlockId) -> Option<(MirOperationId, MirRunResultVariants)> {
        let frame = self.value_of(Self::awaited_frame(unit, block)?)?;

        let (task, variants) = self.observations.get(&frame)?;

        let started = self.started.get(&self.value_of(task)?)?;

        Some((self.of(started)?.0, *variants))
    }

    /// Returns the operation that made the frame which a block awaits.
    fn awaited(&self, unit: &'unit MirUnit, block: MirBlockId) -> Option<MirOperationId> {
        self.awaited_call(unit, block).map(|(operation, _)| operation)
    }

    /// Returns the storages whose values the body moved into the call that made the frame which a block awaits.
    fn moved_into(&self, unit: &'unit MirUnit, block: MirBlockId) -> Vec<MirStorageId> {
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

/// Returns the first operation of a body that names a storage.
fn first_use(unit: &MirUnit, facts: &BodyFacts, storage: MirStorageId) -> Option<MirOperationId> {
    facts
        .order()
        .iter()
        .flat_map(|block| unit.block(*block).expect("an ordered block belongs to its body").operations())
        .copied()
        .find(|operation| {
            let mut names = false;

            unit.operation(*operation)
                .expect("a block's operation belongs to its body")
                .kind()
                .for_each_place_effect(|used, _, _| names |= used == storage);

            names
        })
}
