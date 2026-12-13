use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{ConstantValueId, TypeId};

use super::checks::unread_predicates;
use super::merge::merge_blocks;
use crate::unit::reconstruction::reaches_every_block;
use crate::walk::{for_each_operation_storage, for_each_terminator_storage};
use crate::{
    MirBlockId, MirBlockKind, MirCapacityError, MirEdge, MirOperand, MirOperationId, MirOperationKind, MirStorageId,
    MirStorageKind, MirSwitchCase, MirTerminatorKind, MirUnit, reconstruct_with_edits, unobservable_shields,
};

/// What ending a value may report to the code that ends it, from the least to the most.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum MirCleanupReport {
    /// The end always completes without a report.
    Nothing,
    /// The end completes, and may retain the errors of finalizers that ran inside it.
    Incidents,
    /// The end may also panic or be cancelled.
    Failure,
}

/// What the pruning of cleanup control flow needs to know about the values that end.
pub struct MirCleanupReports<'types> {
    /// What ending a value of a type may report.
    pub of: &'types dyn Fn(TypeId) -> MirCleanupReport,
    /// The state of a collection that only retains incidents.
    pub incidents: ConstantValueId,
}

/// Removes the cleanup control flow that cannot run or has no effect in an elaborated body.
///
/// Lowering gives every exit a cleanup collection, a cancellation shield and a route for each outcome before it knows
/// which values end there. Once the value ends are chosen, a route whose state no operation can produce goes, a shield
/// that covers no operation goes, and an exit whose phases are empty continues directly at its destination. What is left
/// of a check that the body check decided goes too: its predicate call and the code of the result it never has.
///
/// Without `reports`, every value end may report anything. Inlining uses this form, because a call that it replaces
/// no longer has the routes of its outcome.
///
/// # Errors
///
/// Returns an error when the reduced body does not fit its identity spaces.
pub fn prune_cleanup(
    capability: MirConstructionCapability,
    unit: MirUnit,
    reports: Option<&MirCleanupReports<'_>>,
) -> Result<MirUnit, MirCapacityError> {
    let reported = |_, kind: &MirOperationKind| {
        let reported = reports.zip(kind.ended_type());

        reported.map_or(MirCleanupReport::Failure, |(reports, ty)| (reports.of)(ty))
    };

    let incidents = reports.map(|reports| reports.incidents);
    let routes = CollectionStates::new(&unit, &reported, incidents).possible_routes();
    let unread = unread_predicates(&unit);
    let unit = edited(capability, unit, &routes, &unread)?;

    let mut omitted = unobservable_shields(&unit, |_| false);

    omitted.extend(unread_stores(&unit));

    let joined = joined_exits(&unit, &omitted);

    merge_blocks(edited(capability, unit, &joined, &omitted)?)
}

/// Returns the terminators of a body that lose a route when its operations report no more than `reported` says.
pub fn possible_routes(
    unit: &MirUnit,
    reported: &dyn Fn(MirOperationId, &MirOperationKind) -> MirCleanupReport,
) -> BTreeMap<MirBlockId, MirTerminatorKind> {
    CollectionStates::new(unit, reported, None).possible_routes()
}

/// Returns a body with new terminators and without some operations or unreachable blocks, or the same body when nothing
/// changes.
fn edited(
    capability: MirConstructionCapability,
    unit: MirUnit,
    terminators: &BTreeMap<MirBlockId, MirTerminatorKind>,
    omitted: &BTreeSet<MirOperationId>,
) -> Result<MirUnit, MirCapacityError> {
    if terminators.is_empty() && omitted.is_empty() && reaches_every_block(&unit) {
        return Ok(unit);
    }

    let (reduced, _) = reconstruct_with_edits(capability, &unit, terminators, omitted, &BTreeMap::new())?;

    Ok(reduced)
}

/// The temporaries that hold a cleanup state: only constants are stored to them, only switches read them, and only
/// operations that report into a collection change them otherwise.
fn state_storages(unit: &MirUnit) -> BTreeSet<MirStorageId> {
    let mut states = BTreeSet::new();
    let mut other = BTreeSet::new();

    for operation in unit.operations() {
        let kind = operation.kind();

        if let Some((storage, _)) = constant_store(kind) {
            states.insert(storage);

            continue;
        }

        let collection = collected(kind);

        for_each_operation_storage(kind, |storage| {
            if !collection.contains(&storage) {
                other.insert(storage);
            }
        });
    }

    for block in unit.blocks() {
        let terminator = block.terminator().kind();
        let state = switched(terminator);

        for_each_terminator_storage(terminator, |storage| {
            if state != Some(storage) {
                other.insert(storage);
            }
        });
    }

    states.retain(|storage| {
        !other.contains(storage)
            && unit
                .storage(*storage)
                .is_some_and(|data| matches!(data.kind(), MirStorageKind::Temporary))
    });

    states
}

/// Returns the storage and constant of a store that replaces a whole storage with a constant.
fn constant_store(operation: &MirOperationKind) -> Option<(MirStorageId, ConstantValueId)> {
    match operation {
        MirOperationKind::Store {
            destination,
            value: MirOperand::Constant { value, .. },
            ..
        } if destination.projections().is_empty() => Some((destination.storage(), *value)),
        _ => None,
    }
}

/// Returns the storages of the collection that an operation reports into.
fn collected(operation: &MirOperationKind) -> BTreeSet<MirStorageId> {
    operation
        .cleanup_collection()
        .into_iter()
        .flat_map(|collection| collection.places())
        .map(|place| place.storage())
        .collect()
}

impl MirOperationKind {
    /// Returns the type of the value that an operation ends, whose end decides what the operation reports.
    pub const fn ended_type(&self) -> Option<TypeId> {
        match self {
            Self::Cleanup { place, .. }
            | Self::Quiesce { place, .. }
            | Self::ReleaseBuffer { place, .. }
            | Self::Destroy { place, .. } => Some(place.ty()),
            _ => None,
        }
    }
}

/// Returns the storage whose value selects the successor of a switch.
fn switched(terminator: &MirTerminatorKind) -> Option<MirStorageId> {
    match terminator {
        MirTerminatorKind::Switch { discriminant: MirOperand::Copy(place), .. } if place.projections().is_empty() => {
            Some(place.storage())
        }
        _ => None,
    }
}

/// The constants a collection state may hold, as one bit for each constant of the body, or `UNKNOWN`. No bit is set
/// before a store reaches the state.
type Held = u32;

/// Set when an operation or code outside the body may have stored any state.
const UNKNOWN: Held = 1 << 31;

/// A forward search over the successors that the states of a body's collections allow.
struct CollectionStates<'unit> {
    unit: &'unit MirUnit,
    /// What an operation may report into the collections that it names.
    reported: &'unit dyn Fn(MirOperationId, &MirOperationKind) -> MirCleanupReport,
    /// The state of a collection that only retains incidents.
    incidents: Option<ConstantValueId>,
    /// The position of each collection state in the states of a block.
    positions: BTreeMap<MirStorageId, usize>,
    /// The constants stored to collection states, each at the position of its bit.
    constants: Vec<ConstantValueId>,
    /// What each collection state may hold where a block starts.
    entries: BTreeMap<MirBlockId, Box<[Held]>>,
    pending: VecDeque<MirBlockId>,
}

impl<'unit> CollectionStates<'unit> {
    fn new(
        unit: &'unit MirUnit,
        reported: &'unit dyn Fn(MirOperationId, &MirOperationKind) -> MirCleanupReport,
        incidents: Option<ConstantValueId>,
    ) -> Self {
        let positions = state_storages(unit)
            .into_iter()
            .enumerate()
            .map(|(position, storage)| (storage, position))
            .collect::<BTreeMap<_, _>>();

        let mut constants = unit
            .operations()
            .iter()
            .filter_map(|operation| constant_store(operation.kind()))
            .filter(|(storage, _)| positions.contains_key(storage))
            .map(|(_, value)| value)
            .chain(incidents)
            .collect::<Vec<_>>();

        constants.sort_unstable();
        constants.dedup();

        Self {
            unit,
            reported,
            incidents,
            positions,
            constants,
            entries: BTreeMap::new(),
            pending: VecDeque::new(),
        }
    }

    /// Returns the terminators that lose a route no collection state selects.
    fn possible_routes(mut self) -> BTreeMap<MirBlockId, MirTerminatorKind> {
        let mut routes = BTreeMap::new();

        if self.positions.is_empty() {
            return routes;
        }

        self.enter(self.unit.entry(), &vec![0; self.positions.len()]);

        // The cleanup of a destructor's receiver reports to the owner, so it reads none of the body's collections.
        if let Some(continuation) = self.unit.cleanup_continuation() {
            self.enter_anywhere(continuation.tail());
        }

        if let Some(descriptor) = self.unit.frame_descriptor() {
            for state in descriptor.states() {
                self.enter_anywhere(state.entry());
                self.enter_anywhere(state.retention().broadcast());
            }
        }

        while let Some(block) = self.pending.pop_front() {
            self.visit(block);
        }

        for (block, entry) in &self.entries {
            let terminator = self
                .unit
                .block(*block)
                .expect("a visited block belongs to the body")
                .terminator()
                .kind();

            let mut states = entry.clone();

            self.apply(*block, &mut states);

            if let Some((_, held)) = self.held(terminator, &states)
                && let Some(pruned) = self.prune_switch(terminator, held)
            {
                routes.insert(*block, pruned);
            }
        }

        routes
    }

    /// Enters a block that code outside the body's edges may start, such as a resumed frame state.
    fn enter_anywhere(&mut self, block: MirBlockId) {
        self.enter(block, &vec![UNKNOWN; self.positions.len()]);
    }

    fn enter(&mut self, block: MirBlockId, states: &[Held]) {
        let Some(entry) = self.entries.get_mut(&block) else {
            self.entries.insert(block, states.into());
            self.pending.push_back(block);

            return;
        };

        let mut changed = false;

        for (held, incoming) in entry.iter_mut().zip(states) {
            changed |= *held | *incoming != *held;
            *held |= *incoming;
        }

        if changed {
            self.pending.push_back(block);
        }
    }

    fn visit(&mut self, block: MirBlockId) {
        let unit = self.unit;
        let data = unit.block(block).expect("a visited block belongs to the body");
        let mut states = self.entries[&block].clone();

        for operation in data.operations() {
            unit.operation(*operation)
                .expect("a block lists operations of its body")
                .kind()
                .for_each_retained_block(|entry| self.enter_anywhere(entry));
        }

        self.apply(block, &mut states);

        let terminator = data.terminator().kind();

        if let MirTerminatorKind::Switch { cases, otherwise, .. } = terminator
            && let Some((position, mut rest)) = self.held(terminator, &states)
        {
            for case in cases.iter() {
                let selected = rest & self.bit(case.value());

                if selected != 0 {
                    states[position] = selected;
                    self.enter(case.edge().target(), &states);

                    rest &= !selected;
                }
            }

            if rest != 0 {
                states[position] = rest;
                self.enter(otherwise.target(), &states);
            }

            return;
        }

        terminator.for_each_successor(|target| self.enter(target, &states));
    }

    /// Applies the effects of a block's operations on the collection states.
    fn apply(&self, block: MirBlockId, states: &mut [Held]) {
        let data = self.unit.block(block).expect("a visited block belongs to the body");

        for operation in data.operations() {
            let kind = self
                .unit
                .operation(*operation)
                .expect("a block lists operations of its body")
                .kind();

            if let Some((storage, value)) = constant_store(kind) {
                if let Some(position) = self.positions.get(&storage) {
                    states[*position] = self.bit(value);
                }

                continue;
            }

            let reported = match (self.reported)(*operation, kind) {
                MirCleanupReport::Nothing => continue,
                MirCleanupReport::Incidents => self.incidents.map_or(UNKNOWN, |incidents| self.bit(incidents)),
                MirCleanupReport::Failure => UNKNOWN,
            };

            for storage in collected(kind) {
                if let Some(position) = self.positions.get(&storage) {
                    states[*position] |= reported;
                }
            }
        }
    }

    /// Returns the bit of a constant. A constant that no collection state holds has none, and constants beyond the
    /// available bits are unknown.
    fn bit(&self, value: ConstantValueId) -> Held {
        match self.constants.binary_search(&value) {
            Ok(position) => u32::try_from(position)
                .ok()
                .and_then(|position| 1_u32.checked_shl(position))
                .unwrap_or(UNKNOWN),
            Err(_) => 0,
        }
    }

    /// Returns the position and contents of the state that a switch reads, when every store to it on the way there is
    /// known.
    fn held(&self, terminator: &MirTerminatorKind, states: &[Held]) -> Option<(usize, Held)> {
        let position = *self.positions.get(&switched(terminator)?)?;
        let held = states[position];

        (held != 0 && held & UNKNOWN == 0).then_some((position, held))
    }

    /// Returns a switch without the routes that none of the held constants selects, or `None` when every route stays.
    fn prune_switch(&self, terminator: &MirTerminatorKind, held: Held) -> Option<MirTerminatorKind> {
        let MirTerminatorKind::Switch { discriminant, cases, otherwise } = terminator else {
            return None;
        };

        let mut possible = cases
            .iter()
            .filter(|case| held & self.bit(case.value()) != 0)
            .cloned()
            .collect::<Vec<MirSwitchCase>>();

        let selected = possible.iter().fold(0, |selected, case| selected | self.bit(case.value()));
        let falls_through = held & !selected != 0;

        if falls_through && possible.len() == cases.len() {
            return None;
        }

        // The last possible case takes the default route when no other constant can reach it.
        let otherwise = if falls_through {
            otherwise.clone()
        } else {
            possible.pop().expect("a switched state holds a constant").edge().clone()
        };

        Some(if possible.is_empty() {
            MirTerminatorKind::Goto(otherwise)
        } else {
            MirTerminatorKind::Switch {
                discriminant: discriminant.clone(),
                cases: possible.into(),
                otherwise,
            }
        })
    }
}

/// Returns the stores to collection states that nothing reads.
fn unread_stores(unit: &MirUnit) -> Vec<MirOperationId> {
    let mut unread = state_storages(unit);

    for operation in unit.operations() {
        for storage in collected(operation.kind()) {
            unread.remove(&storage);
        }
    }

    for block in unit.blocks() {
        if let Some(storage) = switched(block.terminator().kind()) {
            unread.remove(&storage);
        }
    }

    unit.operations_with_ids()
        .filter(|(_, operation)| constant_store(operation.kind()).is_some_and(|(storage, _)| unread.contains(&storage)))
        .map(|(id, _)| id)
        .collect()
}

/// Returns the exits whose phases only lead on to a later block, with the terminator that goes there directly.
fn joined_exits(unit: &MirUnit, omitted: &BTreeSet<MirOperationId>) -> BTreeMap<MirBlockId, MirTerminatorKind> {
    let mut joined = BTreeMap::new();

    for (block, data) in unit.blocks_with_ids() {
        let MirTerminatorKind::BeginCleanup(start) = data.terminator().kind() else {
            continue;
        };

        let mut edge = start.edge();
        let mut visited = BTreeSet::new();

        while edge.arguments().is_empty() && visited.insert(edge.target()) {
            let target = unit.block(edge.target()).expect("an edge reaches a block of its body");

            if !target.parameters().is_empty() || target.operations().iter().any(|id| !omitted.contains(id)) {
                break;
            }

            let terminator = target.terminator().kind();

            if continues(unit, data.kind(), terminator) {
                joined.insert(block, terminator.clone());
            }

            let Some(next) = jump(terminator) else {
                break;
            };

            edge = next;
        }
    }

    joined
}

/// Returns whether a block of `kind` may end in a terminator of an empty block that follows it.
fn continues(unit: &MirUnit, kind: MirBlockKind, terminator: &MirTerminatorKind) -> bool {
    match terminator {
        MirTerminatorKind::Return { .. } | MirTerminatorKind::Unreachable | MirTerminatorKind::BeginCleanup(_) => true,
        MirTerminatorKind::Goto(edge) => {
            let target = unit.block(edge.target()).expect("an edge reaches a block of its body").kind();

            target == kind || (kind == MirBlockKind::LifecycleResolution && target == MirBlockKind::Ordinary)
        }
        _ => false,
    }
}

/// Returns the edge of a terminator that only continues elsewhere.
fn jump(terminator: &MirTerminatorKind) -> Option<&MirEdge> {
    match terminator {
        MirTerminatorKind::Goto(edge) => Some(edge),
        MirTerminatorKind::BeginCleanup(cleanup) | MirTerminatorKind::ContinueCleanup(cleanup) => Some(cleanup.edge()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundCallResult;
    use bray_mir_construction::MirConstructionCapability;
    use bray_runtime_interface::RuntimeAbiRole;
    use bray_symbols::ConstantValueId;

    use super::{MirCleanupReport, MirCleanupReports, prune_cleanup};
    use crate::test_support::{test_constant_values, test_target, test_type};
    use crate::{
        MirBlockId, MirBlockKind, MirCall, MirCallTarget, MirCleanupCollection, MirCleanupContinuation, MirCleanupEdge,
        MirCleanupPhase, MirEdge, MirOperand, MirOperationKind, MirPlace, MirRuntimeReference, MirSourceAnchor,
        MirStorageKind, MirStoreKind, MirSwitchCase, MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind,
    };

    const RETURN: MirTerminatorKind = MirTerminatorKind::Return { value: None, report: None };

    /// An exit that ends `owner` if it is given, whose failure route reaches a return of the owner.
    struct Exit {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        state: MirPlace,
        owner: MirPlace,
        normal: ConstantValueId,
        failed: ConstantValueId,
    }

    impl Exit {
        fn new() -> Self {
            let bound = bray_testing::test_bound_unit(52);
            let source = MirSourceAnchor::from(bound.key().source());
            let ty = test_type();

            let mut builder = MirUnitBuilder::for_bound(
                MirConstructionCapability::obtain(),
                bound.identity(),
                MirUnitKind::Synchronous,
                test_target(),
            );

            let [state, owner] = std::array::from_fn(|_| {
                let storage = builder
                    .push_storage(source.clone(), MirStorageKind::Temporary, ty)
                    .expect("storage fits");

                MirPlace::new(storage, [], ty)
            });

            let [normal, failed] = test_constant_values();

            Self { builder, source, state, owner, normal, failed }
        }

        fn block(&mut self, kind: MirBlockKind) -> MirBlockId {
            self.builder.push_block(self.source.clone(), kind).expect("block fits")
        }

        fn push(&mut self, block: MirBlockId, kind: MirOperationKind) {
            self.builder
                .push_operation(block, self.source.clone(), kind, None)
                .expect("operation fits");
        }

        fn shield(&mut self, block: MirBlockId, role: RuntimeAbiRole) {
            let ty = self.state.ty();
            let runtime = MirRuntimeReference::new(role, self.builder.target().runtime_abi());

            let call = MirCall::protocol(MirCallTarget::Runtime(runtime), BoundCallResult::Immediate(ty), [], []);

            self.builder
                .push_operation(block, self.source.clone(), MirOperationKind::Call(call), Some(ty))
                .expect("operation fits");
        }

        fn end(&mut self, block: MirBlockId, kind: MirTerminatorKind) {
            self.builder.set_terminator(block, self.source.clone(), kind);
        }

        fn finish(mut self, ends: bool) -> MirUnit {
            let entry = self.block(MirBlockKind::Ordinary);
            let broadcast = self.block(MirBlockKind::CleanupBroadcast);

            let [lifecycle, failed, completed] = std::array::from_fn(|_| self.block(MirBlockKind::LifecycleResolution));

            let next = self.block(MirBlockKind::Ordinary);

            self.push(
                entry,
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: self.state.clone(),
                    value: MirOperand::Constant { value: self.normal, ty: self.state.ty() },
                },
            );

            self.shield(entry, RuntimeAbiRole::CleanupShieldEnter);

            self.end(
                entry,
                MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(
                    MirCleanupPhase::TaskCancellation,
                    MirEdge::new(broadcast, []),
                )),
            );

            self.end(
                broadcast,
                MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                    MirCleanupPhase::LifecycleResolution,
                    MirEdge::new(lifecycle, []),
                )),
            );

            if ends {
                let collection = MirCleanupCollection::new(self.state.clone(), self.owner.clone());

                self.push(
                    lifecycle,
                    MirOperationKind::Destroy {
                        place: self.owner.clone(),
                        collection: Some(Box::new(collection)),
                        abandoned: None,
                    },
                );
            }

            self.shield(lifecycle, RuntimeAbiRole::CleanupShieldLeave);

            self.end(
                lifecycle,
                MirTerminatorKind::Switch {
                    discriminant: MirOperand::Copy(self.state.clone()),
                    cases: [MirSwitchCase::new(self.failed, MirEdge::new(failed, []))].into(),
                    otherwise: MirEdge::new(completed, []),
                },
            );

            self.end(
                failed,
                MirTerminatorKind::Return {
                    value: Some(MirOperand::Copy(self.owner.clone())),
                    report: None,
                },
            );

            self.end(completed, MirTerminatorKind::Goto(MirEdge::new(next, [])));
            self.end(next, RETURN);

            let unit = self.builder.finish(entry);

            unit.validate().expect("the test body is valid");

            unit
        }
    }

    /// Prunes a body in which ending a value may report `report`, and the collection's other state is `incidents`.
    fn prune_with(unit: MirUnit, report: MirCleanupReport, incidents: ConstantValueId) -> MirUnit {
        let reports = MirCleanupReports { of: &|_| report, incidents };

        prune_cleanup(MirConstructionCapability::obtain(), unit, Some(&reports)).expect("the reduced body fits")
    }

    fn prune(unit: MirUnit) -> MirUnit {
        let [normal, _] = test_constant_values();

        prune_with(unit, MirCleanupReport::Failure, normal)
    }

    /// Whether some block chooses between the routes of an exit.
    fn chooses(unit: &MirUnit) -> bool {
        unit.blocks()
            .iter()
            .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Switch { .. }))
    }

    #[test]
    fn an_exit_that_ends_nothing_disappears() {
        let pruned = prune(Exit::new().finish(false));

        let [entry] = pruned.blocks() else {
            panic!("only the entry block remains: {:?}", pruned.blocks());
        };

        assert!(entry.operations().is_empty());
        assert_eq!(*entry.terminator().kind(), RETURN);
        assert!(pruned.storages().is_empty());
    }

    #[test]
    fn an_exit_that_may_fail_keeps_its_shield_and_failure_route() {
        let unit = Exit::new().finish(true);

        let pruned = prune(unit.clone());

        assert!(chooses(&pruned));
        assert_eq!(pruned.operations(), unit.operations());
    }

    #[test]
    fn an_end_that_reports_nothing_leaves_only_the_normal_route() {
        let exit = Exit::new();
        let normal = exit.normal;
        let unit = exit.finish(true);

        let pruned = prune_with(unit.clone(), MirCleanupReport::Nothing, normal);

        assert!(chooses(&unit));
        assert!(!chooses(&pruned));

        assert!(
            pruned
                .operations()
                .iter()
                .any(|operation| matches!(operation.kind(), MirOperationKind::Destroy { .. })),
            "the value still ends"
        );
    }

    #[test]
    fn an_end_that_only_retains_incidents_keeps_no_other_route() {
        let exit = Exit::new();

        let [normal, failed] = [exit.normal, exit.failed];

        let unit = exit.finish(true);

        // The route of `failed` stays only when `failed` is the state that incidents leave.
        assert!(!chooses(&prune_with(unit.clone(), MirCleanupReport::Incidents, normal)));
        assert!(chooses(&prune_with(unit, MirCleanupReport::Incidents, failed)));
    }

    #[test]
    fn a_body_that_does_nothing_itself_keeps_the_cleanup_of_its_receiver() {
        let mut exit = Exit::new();

        let receiver = exit
            .builder
            .push_storage(exit.source.clone(), MirStorageKind::BorrowedParameter(0), exit.owner.ty())
            .expect("storage fits");

        let [entry, end, tail] = std::array::from_fn(|_| exit.block(MirBlockKind::Ordinary));

        exit.end(entry, MirTerminatorKind::Goto(MirEdge::new(end, [])));
        exit.end(end, RETURN);

        exit.push(
            tail,
            MirOperationKind::Destroy {
                place: MirPlace::new(receiver, [], exit.owner.ty()),
                collection: None,
                abandoned: None,
            },
        );

        exit.end(tail, RETURN);

        exit.builder
            .set_cleanup_continuation(Some(MirCleanupContinuation::new(receiver, tail)));

        let pruned = prune(exit.builder.finish(entry));
        let continuation = pruned.cleanup_continuation().expect("the receiver still has its cleanup");
        let cleanup = pruned.block(continuation.tail()).expect("the tail remains");

        assert_eq!(cleanup.operations().len(), 1);
    }
}
