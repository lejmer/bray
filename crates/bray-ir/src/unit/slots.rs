//! Joins temporaries that only pass one value along.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bray_mir_construction::MirConstructionCapability;
use bray_symbols::TypeId;

use super::reconstruction::{Edits, reconstruct_with_slots};
use crate::walk::{for_each_operation_storage, for_each_terminator_storage, visit_place_operands};
use crate::{
    MirBlockId, MirCapacityError, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirStorageId,
    MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirValueOrigin,
};

/// Lets temporaries share one storage when a value moves from one to the other and they never hold values at the same
/// time.
///
/// Inlining chains the temporaries of a callee and its caller. A failure report, for example, moves through one slot
/// for each inlined body on its way out, and every move copies it. The slots whose reports leave the body share one
/// storage as well, so that code generation can place all of them in the outcome of the caller.
///
/// # Errors
///
/// Returns an error when the reduced body does not fit its identity spaces.
pub fn join_moved_slots(capability: MirConstructionCapability, unit: MirUnit) -> Result<MirUnit, MirCapacityError> {
    // Code outside the body also reads and writes the storages of a frame and of a cleanup continuation.
    if unit.frame_descriptor().is_some() || unit.cleanup_continuation().is_some() {
        return Ok(unit);
    }

    let moves = slot_moves(&unit);
    let mut pairs = moves.iter().map(|(_, slots)| *slots).collect::<Vec<_>>();

    // The reports that leave the body all end in the outcome of its caller.
    let propagated = propagated_slots(&unit).unwrap_or_default().into_iter().collect::<Vec<_>>();

    for (position, slot) in propagated.iter().enumerate() {
        pairs.extend(propagated[..position].iter().map(|earlier| (*slot, *earlier)));
    }

    let temporaries = joinable_temporaries(&unit);

    pairs.retain(|(one, other)| match (temporaries.get(one), temporaries.get(other)) {
        (Some(one), Some(other)) => one == other,
        _ => false,
    });

    if pairs.is_empty() {
        return Ok(unit);
    }

    let slots = pairs.iter().flat_map(|(one, other)| [*one, *other]).collect();
    let overlaps = Overlaps::find(&unit, slots);
    let joined = joined_slots(&pairs, &overlaps);

    if joined.is_empty() {
        return Ok(unit);
    }

    let shared = |storage| joined.get(&storage).copied().unwrap_or(storage);

    let omitted = moves
        .iter()
        .filter(|(_, (source, destination))| shared(*source) == shared(*destination))
        .map(|(operation, _)| *operation)
        .collect();

    reconstruct_with_slots(capability, &unit, &omitted, &joined)
}

/// Returns the moves of one whole storage into another one.
fn slot_moves(unit: &MirUnit) -> Vec<(MirOperationId, (MirStorageId, MirStorageId))> {
    unit.blocks()
        .iter()
        .flat_map(|block| block.operations())
        .filter_map(|id| {
            let kind = unit.operation(*id).expect("a MIR block retains its operations").kind();

            whole_move(kind).map(|slots| (*id, slots))
        })
        .collect()
}

/// Returns the temporaries that the body reaches only by name, with their types.
fn joinable_temporaries(unit: &MirUnit) -> BTreeMap<MirStorageId, TypeId> {
    // A pointer that names a temporary reaches it without a reference to it.
    let addressed = unit
        .storages()
        .iter()
        .filter_map(|storage| storage.addresses())
        .map(MirPlace::storage)
        .collect::<BTreeSet<_>>();

    unit.storages_with_ids()
        .filter(|(id, data)| matches!(data.kind(), MirStorageKind::Temporary) && !addressed.contains(id))
        .map(|(id, data)| (id, data.ty()))
        .collect()
}

/// Returns the whole storages whose reports leave the unit, or nothing when a report leaves it from elsewhere. Cleanup
/// edges carry reports as block parameters, so the search follows them to their sources.
pub fn propagated_slots(unit: &MirUnit) -> Option<BTreeSet<MirStorageId>> {
    let mut incoming = BTreeMap::<MirBlockId, Vec<&[MirOperand]>>::new();
    let mut pending = Vec::new();

    for block in unit.blocks() {
        let terminator = block.terminator().kind();

        terminator.for_each_edge(|edge| {
            incoming.entry(edge.target()).or_default().push(edge.arguments());
        });

        if let MirTerminatorKind::PropagatePanic { report, .. }
        | MirTerminatorKind::PropagateCancellation { report, .. } = terminator
        {
            pending.push(report);
        }
    }

    let mut published = BTreeSet::new();
    let mut visited = BTreeSet::new();

    while let Some(report) = pending.pop() {
        match report {
            MirOperand::Immediate { .. } => {}
            MirOperand::Move(place) if place.projections().is_empty() => {
                published.insert(place.storage());
            }
            MirOperand::Value(value) if visited.insert(*value) => {
                let block = match unit.value(*value)?.origin() {
                    MirValueOrigin::BlockParameter(block) => block,
                    // A fresh panic owns no slot, like an empty report.
                    MirValueOrigin::Operation(operation)
                        if matches!(unit.operation(operation)?.kind(), MirOperationKind::PanicReport(_)) =>
                    {
                        continue;
                    }
                    MirValueOrigin::Operation(_) => return None,
                };

                let index = unit
                    .block(block)?
                    .parameters()
                    .iter()
                    .position(|parameter| parameter == value)?;

                for arguments in incoming.get(&block).into_iter().flatten() {
                    pending.push(arguments.get(index)?);
                }
            }
            MirOperand::Value(_) => {}
            _ => return None,
        }
    }

    Some(published)
}

/// Returns the source and destination of an operation that moves one whole storage into another.
fn whole_move(kind: &MirOperationKind) -> Option<(MirStorageId, MirStorageId)> {
    match kind {
        MirOperationKind::Store {
            kind: MirStoreKind::Initialize,
            destination,
            value: MirOperand::Move(source),
        } if source.projections().is_empty() && destination.projections().is_empty() => {
            Some((source.storage(), destination.storage()))
        }
        _ => None,
    }
}

/// Maps every slot that joins another one to the storage they share.
fn joined_slots(pairs: &[(MirStorageId, MirStorageId)], overlaps: &Overlaps) -> BTreeMap<MirStorageId, MirStorageId> {
    let mut joined = BTreeMap::<MirStorageId, MirStorageId>::new();
    let mut groups = BTreeMap::<MirStorageId, Vec<MirStorageId>>::new();

    for (source, destination) in pairs {
        let [source, destination] =
            [source, destination].map(|storage| joined.get(storage).copied().unwrap_or(*storage));

        if source == destination {
            continue;
        }

        let members = |shared| groups.get(&shared).cloned().unwrap_or_else(|| vec![shared]);

        let [mut kept, added] = [members(destination), members(source)];

        if kept.iter().any(|one| added.iter().any(|other| overlaps.contains(*one, *other))) {
            continue;
        }

        joined.extend(added.iter().map(|storage| (*storage, destination)));
        groups.remove(&source);
        kept.extend(added);
        groups.insert(destination, kept);
    }

    joined
}

/// The slots that only pass a value on to later operations of the same block.
///
/// Lowering puts each argument of a call into a temporary, so that the argument ends when a later one fails. Where none
/// can fail, the call can take the value directly.
#[derive(Default)]
pub(super) struct PassedValues {
    /// The operations that fill the slots.
    pub(super) stores: BTreeSet<MirOperationId>,
    /// What each slot passes on.
    pub(super) values: BTreeMap<MirStorageId, MirOperand>,
}

impl PassedValues {
    /// Finds the slots of a unit that gets one block for each run of `runs`.
    pub(super) fn find(edits: Edits<'_>, runs: &[Vec<MirBlockId>]) -> Self {
        let unit = edits.unit;
        let mut slots = BTreeMap::<MirStorageId, Option<PassingSlot<'_>>>::new();
        let mut order = Vec::new();

        // What a pointer addresses and what a proof is about names these storages outside the operations.
        for place in unit.storages().iter().filter_map(|storage| storage.addresses()) {
            slots.insert(place.storage(), None);

            visit_place_operands(place, &mut |operand| {
                if let MirOperand::Copy(place) | MirOperand::Move(place) = operand {
                    slots.insert(place.storage(), None);
                }
            });
        }

        slots.extend(unit.required_proofs().iter().filter_map(|(_, proof)| Some((proof.storage()?, None))));

        for (run, blocks) in runs.iter().enumerate() {
            for block in blocks {
                for (id, operation) in edits.operations(*block) {
                    let kind = operation.kind();

                    let filled = filled_slot(unit, kind)
                        .filter(|(storage, _)| !slots.contains_key(storage))
                        .map(|(storage, value)| (storage, PassingSlot { run, store: id, value, references: 1 }));

                    kind.for_each_operand(|operand| take(&mut slots, run, operand));

                    for_each_operation_storage(kind, |storage| refer(&mut slots, storage));

                    if let Some((storage, slot)) = filled {
                        slots.insert(storage, Some(slot));
                        order.push(storage);
                    }
                }

                let terminator = edits.terminator(*block);

                terminator.for_each_input(|operand| take(&mut slots, run, operand));

                terminator.for_each_edge(|edge| {
                    for argument in edge.arguments() {
                        argument.for_each_operand(|operand| take(&mut slots, run, operand));
                    }
                });

                for_each_terminator_storage(terminator, |storage| refer(&mut slots, storage));
            }
        }

        let mut passed = Self::default();

        for storage in order {
            let Some(Some(slot)) = slots.get(&storage) else {
                continue;
            };

            // A value from another slot is only known when that slot passes it on as well.
            let is_known = match slot.value {
                MirOperand::Copy(source) | MirOperand::Move(source) => {
                    source.projections().is_empty() && passed.values.contains_key(&source.storage())
                }
                _ => true,
            };

            if slot.references == 1 && is_known {
                passed.stores.insert(slot.store);
                passed.values.insert(storage, slot.value.clone());
            }
        }

        passed
    }

    pub(super) fn is_empty(&self) -> bool {
        self.stores.is_empty()
    }
}

struct PassingSlot<'unit> {
    run: usize,
    store: MirOperationId,
    value: &'unit MirOperand,
    /// How many references to the slot are left that a value can't take the place of, with the one of the store.
    references: usize,
}

/// Returns the slot that an operation fills with a value.
fn filled_slot<'unit>(unit: &MirUnit, kind: &'unit MirOperationKind) -> Option<(MirStorageId, &'unit MirOperand)> {
    let MirOperationKind::Store {
        kind: MirStoreKind::Initialize,
        destination,
        value,
    } = kind
    else {
        return None;
    };

    let storage = unit.storage(destination.storage())?;

    (destination.projections().is_empty()
        && matches!(storage.kind(), MirStorageKind::Temporary | MirStorageKind::Local)
        && unit.operand_type(value) == Some(storage.ty()))
    .then_some((destination.storage(), value))
}

/// Notes that an operand takes the whole value of a slot. `refer` counts the operand as a reference as well.
fn take(slots: &mut BTreeMap<MirStorageId, Option<PassingSlot<'_>>>, run: usize, operand: &MirOperand) {
    if let MirOperand::Copy(place) | MirOperand::Move(place) = operand
        && place.projections().is_empty()
        && let Some(Some(slot)) = slots.get_mut(&place.storage())
        && slot.run == run
    {
        slot.references -= 1;
    }
}

/// Notes a reference to a storage. One that comes before the store or without it makes the storage more than a slot.
fn refer(slots: &mut BTreeMap<MirStorageId, Option<PassingSlot<'_>>>, storage: MirStorageId) {
    if let Some(slot) = slots.entry(storage).or_insert(None) {
        slot.references += 1;
    }
}

/// The pairs of slots that may hold values at the same time.
struct Overlaps {
    slots: BTreeSet<MirStorageId>,
    pairs: BTreeSet<(MirStorageId, MirStorageId)>,
}

impl Overlaps {
    /// Follows every path with the slots that may hold a value on it. A slot holds a value from its first reference
    /// until the whole slot is moved out.
    fn find(unit: &MirUnit, slots: BTreeSet<MirStorageId>) -> Self {
        let mut overlaps = Self { slots, pairs: BTreeSet::new() };
        let mut entries = BTreeMap::<MirBlockId, BTreeSet<MirStorageId>>::from([(unit.entry(), BTreeSet::new())]);
        let mut pending = VecDeque::from([unit.entry()]);

        while let Some(id) = pending.pop_front() {
            let block = unit.block(id).expect("a MIR edge enters a block of its unit");
            let mut held = entries[&id].clone();

            for operation in block.operations() {
                let kind = unit.operation(*operation).expect("a MIR block retains its operations").kind();

                kind.for_each_place_effect(|storage, projections, effect| {
                    let taken = effect == MirPlaceEffect::Move || takes_report(kind, storage);

                    overlaps.apply(&mut held, storage, taken && projections.is_empty());
                });
            }

            let terminator = block.terminator().kind();

            terminator.for_each_place_effect(|storage, projections, effect| {
                overlaps.apply(&mut held, storage, effect == MirPlaceEffect::Move && projections.is_empty());
            });

            terminator.for_each_successor_edge(|successor| {
                let mut held = held.clone();

                // A failed call writes its report before the edge reads its arguments.
                for written in [true, false] {
                    successor.for_each_place_effect(|storage, projections, effect| {
                        if written == (effect == MirPlaceEffect::Initialize) {
                            overlaps.apply(
                                &mut held,
                                storage,
                                effect == MirPlaceEffect::Move && projections.is_empty(),
                            );
                        }
                    });
                }

                let known = entries.contains_key(&successor.target());
                let entry = entries.entry(successor.target()).or_default();
                let before = entry.len();

                entry.extend(held);

                if !known || entry.len() > before {
                    pending.push_back(successor.target());
                }
            });
        }

        overlaps
    }

    /// Follows one reference to a storage. The slot is empty afterwards when the reference takes its whole value.
    fn apply(&mut self, held: &mut BTreeSet<MirStorageId>, storage: MirStorageId, taken: bool) {
        if taken {
            held.remove(&storage);
        } else if self.slots.contains(&storage) {
            held.insert(storage);

            // Another path can have left a value in the other slot, also when this one already holds a value.
            for other in held.iter().filter(|other| **other != storage) {
                self.pairs.insert((storage.min(*other), storage.max(*other)));
            }
        }
    }

    fn contains(&self, one: MirStorageId, other: MirStorageId) -> bool {
        self.pairs.contains(&(one.min(other), one.max(other)))
    }
}

/// Returns whether an operation takes over the report that it names as this place.
fn takes_report(kind: &MirOperationKind, storage: MirStorageId) -> bool {
    match kind {
        MirOperationKind::SuppressReport { incident: report, .. } | MirOperationKind::ReportPanic { report, .. } => {
            report.storage() == storage
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use bray_mir_construction::MirConstructionCapability;
    use bray_runtime_interface::RuntimeAbiRole;
    use bray_symbols::TypeId;
    use bray_testing::test_bound_unit;

    use super::join_moved_slots;
    use crate::test_support::{test_other_type, test_target, test_type};
    use crate::{
        MirBlockId, MirBlockKind, MirCallReportEdge, MirEdge, MirImmediateValue, MirOperand, MirOperationKind,
        MirOutgoingOwner, MirPlace, MirRuntimeReference, MirSourceAnchor, MirStorageKind, MirStoreKind,
        MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind,
    };

    struct Body {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        ty: TypeId,
    }

    impl Body {
        fn new() -> Self {
            let bound = test_bound_unit(77);

            Self {
                builder: MirUnitBuilder::for_bound(
                    MirConstructionCapability::obtain(),
                    bound.identity(),
                    MirUnitKind::Synchronous,
                    test_target(),
                ),
                source: MirSourceAnchor::from(bound.key().source()),
                ty: test_type(),
            }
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

        fn pass(&mut self, block: MirBlockId, source: &MirPlace, destination: &MirPlace) {
            let kind = MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: destination.clone(),
                value: MirOperand::Move(source.clone()),
            };

            self.builder
                .push_operation(block, self.source.clone(), kind, None)
                .expect("a test operation fits");
        }

        fn end(&mut self, block: MirBlockId, terminator: MirTerminatorKind) {
            self.builder.set_terminator(block, self.source.clone(), terminator);
        }

        fn branch(&mut self, block: MirBlockId, then_edge: MirEdge, else_edge: MirEdge) {
            let condition = MirOperand::Immediate {
                value: MirImmediateValue::Boolean(true),
                ty: test_other_type(),
            };

            self.end(block, MirTerminatorKind::Branch { condition, then_edge, else_edge });
        }

        /// Ends `block` with a call outcome whose report arrives in `report` where `failed` starts.
        fn check(&mut self, block: MirBlockId, completed: MirBlockId, failed: MirBlockId, report: &MirPlace) {
            self.check_apart(block, completed, failed, [report, report]);
        }

        /// Ends `block` with a call outcome whose panic and cancellation arrive in separate reports.
        fn check_apart(
            &mut self,
            block: MirBlockId,
            completed: MirBlockId,
            failed: MirBlockId,
            reports: [&MirPlace; 2],
        ) {
            let admission = MirOperationKind::AdmitOutgoing {
                owner: MirOutgoingOwner::Value(self.ty),
                runtime: MirRuntimeReference::new(
                    RuntimeAbiRole::OutgoingAdmission,
                    self.builder.target().runtime_abi(),
                ),
            };

            self.builder
                .push_operation(block, self.source.clone(), admission, None)
                .expect("a test operation fits");

            let [panicked, cancelled] =
                reports.map(|report| MirCallReportEdge::new(MirEdge::new(failed, []), report.clone()));

            self.end(
                block,
                MirTerminatorKind::CheckCallOutcome {
                    completed: MirEdge::new(completed, []),
                    panicked,
                    cancelled,
                    returned_input: None,
                },
            );
        }

        fn joined(self, entry: MirBlockId) -> MirUnit {
            join_moved_slots(MirConstructionCapability::obtain(), self.builder.finish(entry))
                .expect("a reduced test body fits")
        }
    }

    fn stores(unit: &MirUnit) -> usize {
        unit.operations()
            .iter()
            .filter(|operation| matches!(operation.kind(), MirOperationKind::Store { .. }))
            .count()
    }

    fn returned(place: &MirPlace) -> MirTerminatorKind {
        MirTerminatorKind::Return { value: Some(MirOperand::Move(place.clone())) }
    }

    #[test]
    fn a_report_that_passes_through_a_chain_of_slots_stays_in_one() {
        let mut body = Body::new();

        let [entry, completed, failed] = std::array::from_fn(|_| body.block());

        let [first, second, third] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        body.check(entry, completed, failed, &first);
        body.end(completed, MirTerminatorKind::Unreachable);
        body.pass(failed, &first, &second);
        body.pass(failed, &second, &third);
        body.end(failed, returned(&third));

        let unit = body.joined(entry);

        assert_eq!(unit.storages().len(), 1);
        assert_eq!(stores(&unit), 0);
    }

    fn propagated(body: &Body, place: &MirPlace) -> MirTerminatorKind {
        MirTerminatorKind::PropagatePanic {
            report: MirOperand::Move(place.clone()),
            runtime: MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, body.builder.target().runtime_abi()),
        }
    }

    #[test]
    fn reports_that_leave_on_separate_paths_share_a_slot() {
        let mut body = Body::new();

        let [entry, next, completed, first_failed, second_failed] = std::array::from_fn(|_| body.block());

        let [first, second] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        body.check(entry, next, first_failed, &first);
        body.check(next, completed, second_failed, &second);
        body.end(completed, MirTerminatorKind::Return { value: None });

        for (block, report) in [(first_failed, &first), (second_failed, &second)] {
            let terminator = propagated(&body, report);

            body.end(block, terminator);
        }

        assert_eq!(body.joined(entry).storages().len(), 1);
    }

    #[test]
    fn a_report_that_waits_while_another_one_can_leave_keeps_its_slot() {
        let mut body = Body::new();

        let [entry, completed, first_failed, second_failed] = std::array::from_fn(|_| body.block());

        let [first, second] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        body.check(entry, completed, first_failed, &first);
        body.check(first_failed, completed, second_failed, &second);

        for (block, report) in [(completed, &first), (second_failed, &second)] {
            let terminator = propagated(&body, report);

            body.end(block, terminator);
        }

        assert_eq!(body.joined(entry).storages().len(), 2);
    }

    #[test]
    fn a_slot_that_still_holds_a_value_keeps_its_own_storage() {
        let mut body = Body::new();

        let [entry, completed, failed, again, last] = std::array::from_fn(|_| body.block());

        let [incident, primary] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        // The second failure reports into the first slot while the other one keeps the first report.
        body.check(entry, completed, failed, &incident);
        body.end(completed, MirTerminatorKind::Unreachable);
        body.pass(failed, &incident, &primary);
        body.end(failed, MirTerminatorKind::Goto(MirEdge::new(again, [])));
        body.check(again, completed, last, &incident);
        body.end(last, returned(&primary));

        let unit = body.joined(entry);

        assert_eq!(unit.storages().len(), 2);
        assert_eq!(stores(&unit), 1);
    }

    #[test]
    fn only_temporaries_share_a_storage() {
        let mut body = Body::new();

        let [entry, completed, failed] = std::array::from_fn(|_| body.block());

        let report = body.slot(MirStorageKind::Temporary);
        let local = body.slot(MirStorageKind::Local);

        body.check(entry, completed, failed, &report);
        body.end(completed, MirTerminatorKind::Unreachable);
        body.pass(failed, &report, &local);
        body.end(failed, returned(&local));

        let unit = body.joined(entry);

        assert_eq!(unit.storages().len(), 2);
        assert_eq!(stores(&unit), 1);
    }

    #[test]
    fn a_value_from_another_path_keeps_its_slot_through_a_later_failure() {
        let mut body = Body::new();

        let [entry, completed, failed, other, joined, last] = std::array::from_fn(|_| body.block());

        let [incident, primary] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        // One path leaves its value in the first slot and the other path in the second one.
        body.check(entry, other, failed, &incident);
        body.end(failed, MirTerminatorKind::Goto(MirEdge::new(joined, [])));
        body.check(other, completed, last, &incident);
        body.pass(last, &incident, &primary);
        body.end(last, MirTerminatorKind::Goto(MirEdge::new(joined, [])));
        body.check(joined, completed, completed, &incident);
        body.end(completed, returned(&primary));

        let unit = body.joined(entry);

        assert_eq!(unit.storages().len(), 2);
        assert_eq!(stores(&unit), 1);
    }

    #[test]
    fn a_move_on_one_edge_leaves_the_value_on_the_other_edge() {
        let mut body = Body::new();

        let [entry, completed, failed, taken, kept, last] = std::array::from_fn(|_| body.block());

        let [incident, primary] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        body.builder
            .push_block_parameter(taken, body.source.clone(), body.ty)
            .expect("a test parameter fits");

        body.check(entry, completed, failed, &incident);
        body.end(completed, MirTerminatorKind::Unreachable);
        body.pass(failed, &incident, &primary);

        body.branch(
            failed,
            MirEdge::new(taken, [MirOperand::Move(primary.clone())]),
            MirEdge::new(kept, []),
        );

        body.end(taken, MirTerminatorKind::Unreachable);
        body.check(kept, completed, last, &incident);
        body.end(last, returned(&primary));

        let unit = body.joined(entry);

        assert_eq!(unit.storages().len(), 2);
        assert_eq!(stores(&unit), 1);
    }

    #[test]
    fn a_report_that_takes_over_another_one_keeps_its_own_slot() {
        let mut body = Body::new();

        let [entry, completed, failed, moved, suppressed] = std::array::from_fn(|_| body.block());

        let [incident, primary] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        body.check(entry, completed, failed, &incident);
        body.end(completed, MirTerminatorKind::Unreachable);
        body.branch(failed, MirEdge::new(moved, []), MirEdge::new(suppressed, []));
        body.pass(moved, &incident, &primary);
        body.end(moved, returned(&primary));

        let suppress = MirOperationKind::SuppressReport {
            report: primary.clone(),
            incident,
            runtime: MirRuntimeReference::new(
                RuntimeAbiRole::PanicReportSuppression,
                body.builder.target().runtime_abi(),
            ),
        };

        body.builder
            .push_operation(suppressed, body.source.clone(), suppress, None)
            .expect("a test operation fits");

        body.end(suppressed, returned(&primary));

        assert_eq!(body.joined(entry).storages().len(), 2);
    }

    #[test]
    fn each_failure_of_a_call_fills_its_own_report() {
        let mut body = Body::new();

        let [entry, completed, first_failed, second_failed] = std::array::from_fn(|_| body.block());

        let [waiting, panicked, cancelled] = std::array::from_fn(|_| body.slot(MirStorageKind::Temporary));

        // Both failures of the second call enter one block while the first report still waits.
        body.check(entry, completed, first_failed, &waiting);
        body.check_apart(first_failed, completed, second_failed, [&panicked, &cancelled]);
        body.pass(completed, &cancelled, &waiting);
        body.end(completed, returned(&waiting));
        body.end(second_failed, returned(&waiting));

        let unit = body.joined(entry);

        assert_eq!(unit.storages().len(), 3);
        assert_eq!(stores(&unit), 1);
    }
}
