//! Finds the storages that a protected frame has to keep while it is suspended.

use std::collections::{BTreeMap, BTreeSet};

use super::reconstruction::reachable_blocks;
use crate::{
    MirAsyncOperation, MirBlockId, MirFrameState, MirFrameStateId, MirOperationKind, MirPlaceEffect, MirProjectionKind,
    MirStorageId, MirStorageKind, MirTerminatorKind, MirUnit,
};

/// The storages of an async body whose contents or address outlive one run of the body between two suspensions.
///
/// Every other storage is written before it is read in each run that uses it, so it can live on the stack of that run.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MirFrameStorages {
    kept: BTreeSet<MirStorageId>,
    cleared: BTreeSet<MirStorageId>,
}

impl MirFrameStorages {
    /// Follows the body from each entry of its frame. A run starts at the entry of a state or at the broadcast entry of
    /// a state, and ends at a suspension or a return.
    ///
    /// # Panics
    ///
    /// Panics when the unit is no protected frame.
    pub fn find(unit: &MirUnit) -> Self {
        let runs = FrameRuns::new(unit);
        let uses = storage_uses(unit);
        let mut walk = Walk::new(unit.blocks().len());
        let mut found = Self::default();

        for ((storage, data), uses) in unit.storages_with_ids().zip(&uses) {
            let starts_written = match data.kind() {
                // Statics and borrowed parameters lie elsewhere, and a completed result has its own field.
                MirStorageKind::Static(_) | MirStorageKind::BorrowedParameter(_) | MirStorageKind::FrameCompletion => {
                    continue;
                }
                // Each run gets the address of the static again.
                MirStorageKind::NativeStatic(_) => true,
                _ => false,
            };

            let kept = uses.awaited
                || (!starts_written && runs.reads_first(storage, uses, &mut walk))
                || runs.lends_beyond(uses);

            if !kept {
                continue;
            }

            found.kept.insert(storage);

            // The constructor writes parameters, and the body reads an awaited result only after the call wrote it.
            let written_elsewhere = matches!(data.kind(), MirStorageKind::Parameter(_)) || uses.awaited;

            if !written_elsewhere && runs.reads_unwritten(storage, uses, &mut walk) {
                found.cleared.insert(storage);
            }
        }

        found
    }

    /// Returns the storages that need a place in the frame.
    pub const fn kept(&self) -> &BTreeSet<MirStorageId> {
        &self.kept
    }

    /// Returns whether the body can read this kept storage before it writes it for the first time.
    pub fn starts_cleared(&self, storage: MirStorageId) -> bool {
        self.cleared.contains(&storage)
    }
}

/// The blocks where a body uses one storage, in ascending order.
#[derive(Default)]
struct StorageUses {
    /// Blocks that use the contents before they replace them as a whole.
    reads: Vec<usize>,
    /// Blocks that replace the whole contents.
    writes: Vec<usize>,
    /// Blocks that take the address.
    borrows: Vec<usize>,
    /// Whether an awaited call writes its result here while the frame is suspended.
    awaited: bool,
}

impl StorageUses {
    fn read(&mut self, block: usize) {
        if self.writes.last() != Some(&block) && self.reads.last() != Some(&block) {
            self.reads.push(block);
        }
    }

    fn write(&mut self, block: usize) {
        if self.writes.last() != Some(&block) {
            self.writes.push(block);
        }
    }

    fn is_written_in(&self, block: usize) -> bool {
        self.writes.binary_search(&block).is_ok()
    }
}

/// A way into a block from the end of another one.
struct Arrival {
    from: usize,
    /// The storage that receives a whole report on this way.
    replaced: Option<MirStorageId>,
}

/// How the runs of a frame enter, pass through and leave its blocks.
struct FrameRuns {
    /// The ways into each block within one run.
    arrivals: Vec<Vec<Arrival>>,
    /// The blocks that end the run before the one that a block can start.
    preceding: Vec<Vec<usize>>,
    /// Blocks where a run starts.
    entries: Vec<bool>,
    /// Blocks where the first run can start.
    first_entries: Vec<bool>,
    /// Blocks from which a run can reach an end after which another run can follow.
    before_end: Vec<bool>,
}

impl FrameRuns {
    fn new(unit: &MirUnit) -> Self {
        let descriptor = unit.frame_descriptor().expect("only a protected frame keeps storages");
        let count = unit.blocks().len();

        let mut runs = Self {
            arrivals: std::iter::repeat_with(Vec::new).take(count).collect(),
            preceding: vec![Vec::new(); count],
            entries: vec![false; count],
            first_entries: vec![false; count],
            before_end: vec![false; count],
        };

        let entries = |state: MirFrameStateId| {
            // The descriptor numbers its states by position.
            let position = usize::try_from(state.raw()).expect("a frame state fits the address space");
            let state = &descriptor.states()[position];

            [state.entry(), state.retention().broadcast()].map(index)
        };

        for state in descriptor.states() {
            for entry in entries(state.state()) {
                runs.entries[entry] = true;
            }
        }

        let created = descriptor.states().first().map(MirFrameState::state);

        for entry in created.into_iter().chain(descriptor.synchronous_disposal()).flat_map(entries) {
            runs.first_entries[entry] = true;
        }

        let broadcasts = descriptor.states().iter().map(|state| state.retention().broadcast());
        let broadcast_blocks = reachable_blocks(unit, broadcasts, &BTreeMap::new());

        let mut ends = Vec::new();

        for (id, block) in unit.blocks_with_ids() {
            let from = index(id);

            // A broadcast leaves the frame in its state, however it ends.
            let broadcasts = broadcast_blocks.contains(&id);

            match block.terminator().kind() {
                MirTerminatorKind::Suspend { resume_state, .. } => {
                    ends.push(from);

                    for entry in entries(*resume_state) {
                        runs.preceding[entry].push(from);
                    }
                }
                MirTerminatorKind::Return { .. } => {
                    let completed = descriptor.completion_state().filter(|_| !broadcasts);

                    if broadcasts || completed.is_some() {
                        ends.push(from);
                    }

                    for entry in completed.into_iter().flat_map(entries) {
                        runs.preceding[entry].push(from);
                    }
                }
                MirTerminatorKind::PropagatePanic { .. } | MirTerminatorKind::PropagateCancellation { .. }
                    if broadcasts =>
                {
                    ends.push(from);
                }
                terminator => terminator.for_each_successor_edge(|successor| {
                    let to = index(successor.target());

                    runs.arrivals[to].push(Arrival { from, replaced: successor.replaced_storage() });
                }),
            }
        }

        while let Some(block) = ends.pop() {
            if !std::mem::replace(&mut runs.before_end[block], true) {
                ends.extend(runs.arrivals[block].iter().map(|arrival| arrival.from));
            }
        }

        runs
    }

    /// Returns whether a run can use the contents of a storage that an earlier run left there.
    fn reads_first(&self, storage: MirStorageId, uses: &StorageUses, walk: &mut Walk) -> bool {
        walk.reaches(
            &uses.reads,
            |block| self.entries[block],
            |block, pending| self.push_unwritten_arrivals(storage, uses, block, pending),
        )
    }

    /// Returns whether the body can use the contents of a storage that nothing wrote since the frame exists.
    fn reads_unwritten(&self, storage: MirStorageId, uses: &StorageUses, walk: &mut Walk) -> bool {
        walk.reaches(
            &uses.reads,
            |block| self.first_entries[block],
            |block, pending| {
                self.push_unwritten_arrivals(storage, uses, block, pending);

                let preceding = self.preceding[block].iter().copied();

                pending.extend(preceding.filter(|from| !uses.is_written_in(*from)));
            },
        )
    }

    /// Returns whether a run can end after it took the address of a storage. Something can still use that address
    /// later, also through a pointer that the body no longer names.
    fn lends_beyond(&self, uses: &StorageUses) -> bool {
        uses.borrows.iter().any(|block| self.before_end[*block])
    }

    fn push_unwritten_arrivals(
        &self,
        storage: MirStorageId,
        uses: &StorageUses,
        block: usize,
        pending: &mut Vec<usize>,
    ) {
        let arrivals = self.arrivals[block].iter();

        pending.extend(
            arrivals
                .filter(|arrival| arrival.replaced != Some(storage) && !uses.is_written_in(arrival.from))
                .map(|arrival| arrival.from),
        );
    }
}

/// A search over blocks that reuses its buffers between searches.
struct Walk {
    visited: Vec<u32>,
    round: u32,
    pending: Vec<usize>,
}

impl Walk {
    fn new(blocks: usize) -> Self {
        Self {
            visited: vec![0; blocks],
            round: 0,
            pending: Vec::new(),
        }
    }

    /// Returns whether a block that `is_target` accepts is one of `starts` or follows from them through `expand`.
    fn reaches(
        &mut self,
        starts: &[usize],
        is_target: impl Fn(usize) -> bool,
        expand: impl Fn(usize, &mut Vec<usize>),
    ) -> bool {
        self.round += 1;
        self.pending.clear();
        self.pending.extend(starts);

        while let Some(block) = self.pending.pop() {
            if std::mem::replace(&mut self.visited[block], self.round) == self.round {
                continue;
            }

            if is_target(block) {
                return true;
            }

            expand(block, &mut self.pending);
        }

        false
    }
}

/// Collects how each block uses each storage, in storage order.
fn storage_uses(unit: &MirUnit) -> Vec<StorageUses> {
    let mut uses = std::iter::repeat_with(StorageUses::default)
        .take(unit.storages().len())
        .collect::<Vec<_>>();

    for (id, block) in unit.blocks_with_ids() {
        let block_index = index(id);

        for operation in block.operations() {
            let kind = unit.operation(*operation).expect("a MIR block retains its operations").kind();

            // The other effects that initialize a place act through a pointer or keep what is already there.
            let replaces = matches!(
                kind,
                MirOperationKind::Store { .. } | MirOperationKind::Async(MirAsyncOperation::MoveInactiveFrame { .. })
            );

            kind.for_each_place_effect(|storage, projections, effect| {
                let uses = &mut uses[slot(storage)];

                if replaces
                    && projections.is_empty()
                    && matches!(effect, MirPlaceEffect::Initialize | MirPlaceEffect::Assign)
                {
                    uses.write(block_index);
                } else {
                    uses.read(block_index);
                }
            });

            match kind {
                // Behind a pointer the address is not the one of the storage.
                MirOperationKind::Borrow { place, .. }
                    if !place
                        .projections()
                        .iter()
                        .any(|projection| matches!(projection.kind(), MirProjectionKind::Dereference)) =>
                {
                    uses[slot(place.storage())].borrows.push(block_index);
                }
                MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame { composition, .. }) => {
                    if let Some(completion) = composition.completion() {
                        uses[slot(completion)].awaited = true;
                    }
                }
                _ => {}
            }
        }

        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(|storage, _, _| uses[slot(storage)].read(block_index));

        terminator.for_each_successor_edge(|successor| {
            let replaced = successor.replaced_storage();

            successor.for_each_place_effect(|storage, _, _| {
                // Only this way replaces the contents, so `FrameRuns` keeps that with the way.
                if replaced != Some(storage) {
                    uses[slot(storage)].read(block_index);
                }
            });
        });
    }

    uses
}

fn index(block: MirBlockId) -> usize {
    block.to_index().expect("a MIR block has a local slot")
}

fn slot(storage: MirStorageId) -> usize {
    storage.to_index().expect("a MIR storage has a local slot")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bray_mir_construction::MirConstructionCapability;
    use bray_runtime_interface::{ProtectedAsyncFrameId, ProtectedFrameAbiVersions, RuntimeAbiRole, RuntimeAbiVersion};
    use bray_symbols::{BorrowKind, TypeId};
    use bray_testing::test_bound_unit;

    use super::MirFrameStorages;
    use crate::test_support::{test_other_type, test_target, test_type};
    use crate::{
        MirAsyncOperation, MirBlockId, MirBlockKind, MirCallReportEdge, MirCleanupEdge, MirCleanupPhase, MirEdge,
        MirFrameComposition, MirFrameDescriptor, MirFrameReference, MirFrameRetention, MirFrameState, MirFrameStateId,
        MirImmediateValue, MirOperand, MirOperationKind, MirPlace, MirProjection, MirProjectionKind,
        MirRuntimeReference, MirSourceAnchor, MirStorageKind, MirStoreKind, MirSuspensionKind, MirTerminatorKind,
        MirUnitBuilder, MirUnitKind,
    };

    /// A frame that suspends once between `before` and `after`, with a broadcast entry for each of its two states.
    struct Frame {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        ty: TypeId,
        before: MirBlockId,
        after: MirBlockId,
        broadcasts: [MirBlockId; 2],
        completed: Option<MirBlockId>,
        disposal: Option<MirBlockId>,
        ends: BTreeMap<MirBlockId, MirTerminatorKind>,
    }

    impl Frame {
        const ID: ProtectedAsyncFrameId = ProtectedAsyncFrameId::new([7; 32]);
        const ABI: RuntimeAbiVersion = RuntimeAbiVersion::new(1, 0);

        fn new() -> Self {
            let bound = test_bound_unit(78);
            let source = MirSourceAnchor::from(bound.key().source());

            let mut builder = MirUnitBuilder::for_bound(
                MirConstructionCapability::obtain(),
                bound.identity(),
                MirUnitKind::ProtectedAsyncFrame(Self::ID),
                test_target(),
            );

            let [before, after, first, second] = std::array::from_fn(|_| {
                builder
                    .push_block(source.clone(), MirBlockKind::Ordinary)
                    .expect("a test block fits")
            });

            let mut frame = Self {
                builder,
                source,
                ty: test_type(),
                before,
                after,
                broadcasts: [first, second],
                completed: None,
                disposal: None,
                ends: BTreeMap::new(),
            };

            for broadcast in frame.broadcasts {
                frame.end(broadcast, MirTerminatorKind::Return { value: None });
            }

            frame.end(after, MirTerminatorKind::Return { value: None });
            frame.suspend(before);

            frame
        }

        fn slot(&mut self, kind: MirStorageKind) -> MirPlace {
            let storage = self
                .builder
                .push_storage(self.source.clone(), kind, self.ty)
                .expect("a test storage fits");

            MirPlace::new(storage, [], self.ty)
        }

        fn block(&mut self) -> MirBlockId {
            self.builder
                .push_block(self.source.clone(), MirBlockKind::Ordinary)
                .expect("a test block fits")
        }

        fn push(&mut self, block: MirBlockId, kind: MirOperationKind) {
            self.builder
                .push_operation(block, self.source.clone(), kind, None)
                .expect("a test operation fits");
        }

        /// Chooses how a block ends, in place of an earlier choice.
        fn end(&mut self, block: MirBlockId, terminator: MirTerminatorKind) {
            self.ends.insert(block, terminator);
        }

        fn write(&mut self, block: MirBlockId, destination: &MirPlace) {
            let kind = MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: destination.clone(),
                value: MirOperand::Immediate {
                    value: MirImmediateValue::Boolean(true),
                    ty: self.ty,
                },
            };

            self.push(block, kind);
        }

        fn read(&mut self, block: MirBlockId, place: &MirPlace) {
            let result = self.slot(MirStorageKind::Temporary);

            let kind = MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: result,
                value: MirOperand::Copy(place.clone()),
            };

            self.push(block, kind);
        }

        fn borrow(&mut self, block: MirBlockId, place: &MirPlace) {
            self.push(
                block,
                MirOperationKind::Borrow { kind: BorrowKind::Shared, place: place.clone() },
            );
        }

        /// Ends a block with a suspension after which the body continues in `after`.
        fn suspend(&mut self, block: MirBlockId) {
            let suspension = MirTerminatorKind::Suspend {
                kind: MirSuspensionKind::Yield,
                payload: None,
                resume_state: MirFrameStateId::new(1),
                resume: MirEdge::new(self.after, []),
                cancellation: MirCleanupEdge::new(MirCleanupPhase::TaskCancellation, MirEdge::new(self.after, [])),
                registration: MirRuntimeReference::new(RuntimeAbiRole::SuspensionRegistration, Self::ABI),
                wake: MirRuntimeReference::new(RuntimeAbiRole::Wake, Self::ABI),
            };

            self.end(block, suspension);
        }

        /// Adds a state in which the frame cleans up its completed result after the body returned.
        fn complete(&mut self) -> MirBlockId {
            let block = self.block();

            self.end(block, MirTerminatorKind::Unreachable);
            self.completed = Some(block);

            block
        }

        fn storages(mut self) -> MirFrameStorages {
            let [first, second] = self.broadcasts;

            let states = [(self.before, first), (self.after, second)]
                .into_iter()
                .chain(self.completed.or(self.disposal).map(|entry| (entry, second)))
                .zip(0..)
                .map(|((entry, broadcast), state)| {
                    MirFrameState::new(MirFrameStateId::new(state), entry, MirFrameRetention::new(broadcast, []))
                });

            let descriptor = MirFrameDescriptor::new(
                Self::ID,
                Self::ABI,
                ProtectedFrameAbiVersions::uniform(Self::ABI),
                self.ty,
                self.completed.map(|_| MirFrameStateId::new(2)),
                states,
            )
            .expect("a test frame has few states")
            .with_synchronous_disposal(self.disposal.map(|_| MirFrameStateId::new(2)));

            self.builder.set_frame_descriptor(descriptor);

            for (block, terminator) in self.ends {
                self.builder.set_terminator(block, self.source.clone(), terminator);
            }

            MirFrameStorages::find(&self.builder.finish(self.before))
        }
    }

    fn projected(place: &MirPlace, kind: MirProjectionKind) -> MirPlace {
        MirPlace::new(place.storage(), [MirProjection::new(kind, place.ty(), place.ty())], place.ty())
    }

    #[test]
    fn only_a_value_that_is_used_across_a_suspension_stays_in_the_frame() {
        let mut frame = Frame::new();

        let [crossing, earlier, later, rewritten] = std::array::from_fn(|_| frame.slot(MirStorageKind::Local));

        for storage in [&crossing, &earlier, &rewritten] {
            frame.write(frame.before, storage);
        }

        for storage in [&earlier, &rewritten] {
            frame.read(frame.before, storage);
        }

        for storage in [&later, &rewritten] {
            frame.write(frame.after, storage);
        }

        for storage in [&crossing, &later, &rewritten] {
            frame.read(frame.after, storage);
        }

        let storages = frame.storages();

        assert_eq!(storages.kept().iter().collect::<Vec<_>>(), [&crossing.storage()]);
        assert!(!storages.starts_cleared(crossing.storage()));
    }

    #[test]
    fn a_value_written_on_one_way_only_stays_in_the_frame() {
        let mut frame = Frame::new();
        let value = frame.slot(MirStorageKind::Local);

        let [written, joined] = std::array::from_fn(|_| frame.block());

        frame.write(written, &value);
        frame.end(written, MirTerminatorKind::Goto(MirEdge::new(joined, [])));
        frame.read(joined, &value);
        frame.end(joined, MirTerminatorKind::Return { value: None });

        frame.end(
            frame.after,
            MirTerminatorKind::Branch {
                condition: MirOperand::Immediate {
                    value: MirImmediateValue::Boolean(true),
                    ty: test_other_type(),
                },
                then_edge: MirEdge::new(written, []),
                else_edge: MirEdge::new(joined, []),
            },
        );

        let storages = frame.storages();

        assert!(storages.kept().contains(&value.storage()));
        assert!(storages.starts_cleared(value.storage()));
    }

    #[test]
    fn a_value_that_only_the_broadcast_of_a_state_reads_stays_in_the_frame() {
        let mut frame = Frame::new();

        let [retained, scratch] = std::array::from_fn(|_| frame.slot(MirStorageKind::Local));

        frame.write(frame.before, &retained);
        frame.read(frame.broadcasts[1], &retained);
        frame.write(frame.broadcasts[1], &scratch);
        frame.read(frame.broadcasts[1], &scratch);

        // The body uses the same scratch storage in a run of its own.
        frame.write(frame.after, &scratch);
        frame.read(frame.after, &scratch);

        let storages = frame.storages();

        assert_eq!(storages.kept().iter().collect::<Vec<_>>(), [&retained.storage()]);
    }

    #[test]
    fn a_value_that_the_cleanup_of_a_completed_result_reads_stays_in_the_frame() {
        let mut frame = Frame::new();

        let [value, lent] = std::array::from_fn(|_| frame.slot(MirStorageKind::Local));

        let completed = frame.complete();

        frame.write(frame.after, &value);
        frame.read(completed, &value);
        frame.write(frame.after, &lent);
        frame.borrow(frame.after, &lent);

        let storages = frame.storages();

        assert_eq!(storages.kept().iter().collect::<Vec<_>>(), [&value.storage(), &lent.storage()]);
        assert!(!storages.starts_cleared(value.storage()));
    }

    #[test]
    fn the_disposal_of_a_frame_that_never_ran_reads_what_nothing_wrote() {
        let mut frame = Frame::new();
        let value = frame.slot(MirStorageKind::Local);
        let disposal = frame.block();

        frame.disposal = Some(disposal);
        frame.end(disposal, MirTerminatorKind::Return { value: None });
        frame.write(frame.before, &value);
        frame.read(disposal, &value);

        let storages = frame.storages();

        assert!(storages.kept().contains(&value.storage()));
        assert!(storages.starts_cleared(value.storage()));
    }

    #[test]
    fn a_broadcast_that_fails_leaves_the_frame_suspended() {
        let mut frame = Frame::new();

        let [lent, report] = std::array::from_fn(|_| frame.slot(MirStorageKind::Temporary));

        frame.write(frame.broadcasts[1], &lent);
        frame.borrow(frame.broadcasts[1], &lent);
        frame.write(frame.broadcasts[1], &report);

        frame.end(
            frame.broadcasts[1],
            MirTerminatorKind::PropagatePanic {
                report: MirOperand::Move(report),
                runtime: MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, Frame::ABI),
            },
        );

        assert_eq!(frame.storages().kept().iter().collect::<Vec<_>>(), [&lent.storage()]);
    }

    #[test]
    fn a_borrowed_storage_stays_in_the_frame_while_a_suspension_can_follow() {
        let mut frame = Frame::new();

        let [lent, element, late, broadcast, pointer] = std::array::from_fn(|_| frame.slot(MirStorageKind::Local));

        for storage in [&lent, &element, &pointer] {
            frame.write(frame.before, storage);
        }

        frame.borrow(frame.before, &lent);
        frame.borrow(frame.before, &projected(&element, MirProjectionKind::TupleField(0)));

        // This takes the address of what the pointer names, not the address of the pointer.
        frame.borrow(frame.before, &projected(&pointer, MirProjectionKind::Dereference));

        frame.write(frame.after, &late);
        frame.borrow(frame.after, &late);

        // A broadcast leaves the frame suspended, so the address can outlive it.
        frame.write(frame.broadcasts[0], &broadcast);
        frame.borrow(frame.broadcasts[0], &broadcast);

        let storages = frame.storages();

        assert_eq!(
            storages.kept().iter().collect::<Vec<_>>(),
            [&lent.storage(), &element.storage(), &broadcast.storage()]
        );
    }

    #[test]
    fn a_borrow_in_a_loop_reaches_the_suspension_of_the_next_round() {
        let mut frame = Frame::new();
        let lent = frame.slot(MirStorageKind::Local);

        frame.write(frame.after, &lent);
        frame.borrow(frame.after, &lent);
        frame.suspend(frame.after);

        assert!(frame.storages().kept().contains(&lent.storage()));
    }

    #[test]
    fn a_partial_write_does_not_replace_a_value() {
        let mut frame = Frame::new();
        let value = frame.slot(MirStorageKind::Local);

        frame.write(frame.before, &value);
        frame.write(frame.after, &projected(&value, MirProjectionKind::TupleField(0)));
        frame.read(frame.after, &value);

        assert!(frame.storages().kept().contains(&value.storage()));
    }

    #[test]
    fn a_parameter_stays_in_the_frame_only_when_the_body_uses_it() {
        let mut frame = Frame::new();

        let [used, unused] = [0, 1].map(|position| frame.slot(MirStorageKind::Parameter(position)));

        frame.read(frame.before, &used);

        let storages = frame.storages();

        assert!(storages.kept().contains(&used.storage()));
        assert!(!storages.starts_cleared(used.storage()));
        assert!(!storages.kept().contains(&unused.storage()));
    }

    #[test]
    fn the_destination_of_an_awaited_result_stays_in_the_frame() {
        let mut frame = Frame::new();

        let [child, completion] = std::array::from_fn(|_| frame.slot(MirStorageKind::Temporary));

        frame.write(frame.before, &child);

        frame.push(
            frame.before,
            MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame {
                parent: Frame::ID,
                child: MirFrameReference::Erased,
                resume_state: MirFrameStateId::new(1),
                frame: MirOperand::Move(child),
                composition: MirFrameComposition::Completion(completion.storage()),
            }),
        );

        let storages = frame.storages();

        assert_eq!(storages.kept().iter().collect::<Vec<_>>(), [&completion.storage()]);
        assert!(!storages.starts_cleared(completion.storage()));
    }

    #[test]
    fn a_failed_call_replaces_its_report_only_on_the_way_that_carries_it() {
        for reads_after_success in [false, true] {
            let mut frame = Frame::new();
            let report = frame.slot(MirStorageKind::Temporary);

            let [completed, failed] = std::array::from_fn(|_| frame.block());

            for (block, reads) in [(completed, reads_after_success), (failed, true)] {
                if reads {
                    frame.read(block, &report);
                }

                frame.end(block, MirTerminatorKind::Return { value: None });
            }

            let failure = || MirCallReportEdge::new(MirEdge::new(failed, []), report.clone());

            let outcome = MirTerminatorKind::CheckCallOutcome {
                completed: MirEdge::new(completed, []),
                panicked: failure(),
                cancelled: failure(),
                returned_input: None,
            };

            frame.end(frame.after, outcome);

            assert_eq!(frame.storages().kept().contains(&report.storage()), reads_after_success);
        }
    }
}
