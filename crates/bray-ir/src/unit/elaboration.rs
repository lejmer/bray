use std::collections::{BTreeMap, BTreeSet};

use bray_mir_construction::MirConstructionCapability;
use bray_symbols::TypeId;

use crate::{
    MirBlockId, MirCleanupPhase, MirEdge, MirImmediateValue, MirOperand, MirOperationId, MirOperationKind, MirPlace,
    MirPlaceEffect, MirProjection, MirSourceAnchor, MirStorageId, MirStorageKind, MirStoreKind, MirTerminatorKind,
    MirUnit, MirUnitBuilder,
};

use super::MirCapacityError;

/// The cleanup that the body check decides for each scope exit of one body.
///
/// Lowering places a cleanup candidate for every owner whose scope ends at an exit. Cleanup elaboration replaces the
/// candidates of each exit with the value ends the plan lists, and keeps a drop flag for each flagged place.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MirCleanupPlan {
    exits: Box<[MirExitCleanup]>,
    flags: Box<[MirPlace]>,
}

impl MirCleanupPlan {
    /// Creates a plan. Every flag an end names must be one of `flags`.
    pub fn new(exits: impl IntoIterator<Item = MirExitCleanup>, flags: impl IntoIterator<Item = MirPlace>) -> Self {
        let plan = Self {
            exits: exits.into_iter().collect(),
            flags: flags.into_iter().collect(),
        };

        for end in plan.exits.iter().flat_map(|exit| exit.ends.iter()) {
            assert!(
                end.flag.is_none_or(|flag| flag < plan.flags.len()),
                "the end of {:?} names drop flag {:?} outside the plan's {} flags",
                end.place,
                end.flag,
                plan.flags.len()
            );
        }

        plan
    }

    /// Returns the cleanup of each scope exit.
    pub fn exits(&self) -> &[MirExitCleanup] {
        &self.exits
    }

    /// Returns the places whose end a drop flag decides at run time. An end names its flag by its index here.
    pub fn flags(&self) -> &[MirPlace] {
        &self.flags
    }
}

/// The cleanup of one scope exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirExitCleanup {
    candidates: Box<[MirOperationId]>,
    ends: Box<[MirValueEnd]>,
}

impl MirExitCleanup {
    /// Creates the cleanup of an exit from its consecutive candidates and the ends that replace them.
    pub fn new(
        candidates: impl IntoIterator<Item = MirOperationId>,
        ends: impl IntoIterator<Item = MirValueEnd>,
    ) -> Self {
        let exit = Self {
            candidates: candidates.into_iter().collect(),
            ends: ends.into_iter().collect(),
        };

        assert!(!exit.candidates.is_empty(), "a scope exit has at least one cleanup candidate");

        exit
    }

    /// Returns the exit's cleanup candidates, in body order.
    pub fn candidates(&self) -> &[MirOperationId] {
        &self.candidates
    }

    /// Returns the values that may end at the exit, in the order they end.
    pub fn ends(&self) -> &[MirValueEnd] {
        &self.ends
    }
}

/// The end of one value at a scope exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirValueEnd {
    place: MirPlace,
    flag: Option<usize>,
    complete: bool,
}

impl MirValueEnd {
    /// Creates the end of the value in `place`. A flagged value ends only where its drop flag says it holds one.
    /// A complete value's finalizer step has nothing to do, so only its destruction runs.
    pub const fn new(place: MirPlace, flag: Option<usize>, complete: bool) -> Self {
        Self { place, flag, complete }
    }

    /// Returns the place whose value ends.
    pub const fn place(&self) -> &MirPlace {
        &self.place
    }

    /// Returns the index of the drop flag that decides the end at run time, if any.
    pub const fn flag(&self) -> Option<usize> {
        self.flag
    }

    /// Returns whether the value's finalizer step is already complete.
    pub const fn complete(&self) -> bool {
        self.complete
    }
}

/// Applies a cleanup plan to a checked body.
///
/// The plan replaces every cleanup candidate of the body. Each exit's candidates must be consecutive whole-owner cleanups of one phase at the end of their block's effects, and
/// the block's terminator must read no SSA value, so the exit can continue in a new block. Each value end becomes the
/// last effect of its own block, in the exit's phase and collection. A complete lifecycle end becomes a destruction. A flagged end runs only on the branch where its drop flag is set. Each drop flag is a
/// boolean of `flag_type` that starts set for a parameter's value and clear otherwise, and follows every effect on its
/// place or a place around it.
pub fn elaborate_cleanup(
    capability: MirConstructionCapability,
    unit: &MirUnit,
    plan: &MirCleanupPlan,
    flag_type: TypeId,
) -> Result<MirUnit, MirCapacityError> {
    let mut builder = MirUnitBuilder::for_expansion(capability, unit);

    // Elaboration adds no frame state, so an async body keeps its layout.
    if let Some(descriptor) = unit.frame_descriptor() {
        builder.set_frame_descriptor(descriptor.clone());
    }

    let candidates = plan
        .exits()
        .iter()
        .flat_map(|exit| exit.candidates().iter().copied())
        .collect::<BTreeSet<_>>();

    assert!(
        candidates.iter().eq(unit.cleanup_candidates()),
        "the plan for {:?} replaces exactly the body's cleanup candidates",
        unit.key()
    );

    let flags = plan
        .flags()
        .iter()
        .map(|place| {
            let storage = unit
                .storage(place.storage())
                .unwrap_or_else(|| panic!("drop flag place {place:?} names a storage of {:?}", unit.key()));

            builder.push_storage(storage.source().clone(), MirStorageKind::Temporary, flag_type)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut elaboration = Elaboration {
        unit,
        plan,
        flags: &flags,
        flag_type,
        entries: BTreeMap::new(),
    };

    elaboration.place_flags(&mut builder, &candidates)?;
    elaboration.start(&mut builder)?;

    for exit in plan.exits() {
        elaboration.exit(&mut builder, exit)?;
    }

    let elaborated = builder.finish(unit.entry());

    if let Err(error) = elaborated.validate() {
        panic!("cleanup elaboration must produce a valid unit for {:?}: {error}", unit.key());
    }

    Ok(elaborated)
}

/// The cleanup elaboration of one body.
struct Elaboration<'plan> {
    unit: &'plan MirUnit,
    plan: &'plan MirCleanupPlan,
    flags: &'plan [MirStorageId],
    flag_type: TypeId,
    /// Stores that run when control enters a block.
    entries: BTreeMap<MirBlockId, Vec<(MirSourceAnchor, usize, bool)>>,
}

impl Elaboration<'_> {
    /// Adds a store after each effect that changes whether a flagged place holds a value.
    fn place_flags(
        &mut self,
        builder: &mut MirUnitBuilder,
        candidates: &BTreeSet<MirOperationId>,
    ) -> Result<(), MirCapacityError> {
        if self.flags.is_empty() {
            return Ok(());
        }

        for (block, data) in self.unit.blocks_with_ids() {
            let terminator = data.terminator();
            let checked = matches!(terminator.kind(), MirTerminatorKind::CheckCallOutcome { .. });
            let mut operations = Vec::new();

            for (position, operation) in data.operations().iter().enumerate() {
                operations.push(*operation);

                if candidates.contains(operation) {
                    continue;
                }

                let effect = self.unit.operation(*operation).expect("a block lists operations of its body");
                let stores = self.stores(|visit| effect.kind().for_each_place_effect(visit));

                if checked && position + 1 == data.operations().len() {
                    // The outcome check must follow the effect it checks, so its stores run in each successor.
                    terminator.kind().for_each_successor_edge(|successor| {
                        self.enter(successor.target(), effect.source(), &stores);
                    });
                } else {
                    for (flag, set) in stores {
                        operations.push(self.store(builder, block, effect.source(), flag, set, false)?);
                    }
                }
            }

            let mut stores = self.stores(|visit| terminator.kind().for_each_place_effect(visit));
            let mut successors = Vec::new();

            terminator.kind().for_each_successor_edge(|successor| {
                successors.push((successor.target(), self.stores(|visit| successor.for_each_place_effect(visit))));
            });

            if let [(_, edge)] = successors.as_slice() {
                // With one successor, the edge's effects happen whenever the block ends.
                stores.extend_from_slice(edge);
            } else {
                for (target, edge) in &successors {
                    self.enter(*target, terminator.source(), edge);
                }
            }

            for (flag, set) in stores {
                operations.push(self.store(builder, block, terminator.source(), flag, set, false)?);
            }

            builder.set_block_operations(block, operations);
        }

        for (block, stores) in std::mem::take(&mut self.entries) {
            assert_eq!(
                predecessors(self.unit, block),
                1,
                "drop flag stores at the start of {block:?} in {:?} need a block with one predecessor",
                self.unit.key()
            );

            let stores = stores
                .into_iter()
                .map(|(source, flag, set)| self.store(builder, block, &source, flag, set, false))
                .collect::<Result<Vec<_>, _>>()?;

            prepend(builder, block, stores);
        }

        Ok(())
    }

    /// Sets each drop flag at the start of the body: set for a parameter's value, clear otherwise.
    fn start(&self, builder: &mut MirUnitBuilder) -> Result<(), MirCapacityError> {
        let entry = self.unit.entry();

        assert_eq!(
            predecessors(self.unit, entry),
            0,
            "the entry block of {:?} has no predecessor",
            self.unit.key()
        );

        let stores = self
            .plan
            .flags()
            .iter()
            .enumerate()
            .map(|(flag, place)| {
                let storage = self.unit.storage(place.storage()).expect("a flag place names a body storage");
                let set = matches!(storage.kind(), MirStorageKind::Parameter(_));

                self.store(builder, entry, storage.source(), flag, set, true)
            })
            .collect::<Result<Vec<_>, _>>()?;

        prepend(builder, entry, stores);

        Ok(())
    }

    /// Returns the flag stores that the visited effects need, in effect order.
    fn stores(
        &self,
        effects: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) -> Vec<(usize, bool)> {
        let mut stores = Vec::new();

        effects(&mut |storage, projections, effect| {
            let set = match effect {
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign => true,
                MirPlaceEffect::Move | MirPlaceEffect::End => false,
                MirPlaceEffect::Read | MirPlaceEffect::Borrow(_) | MirPlaceEffect::Update => return,
            };

            for (flag, place) in self.plan.flags().iter().enumerate() {
                if place.storage() == storage && place.projections().starts_with(projections) {
                    stores.push((flag, set));
                }
            }
        });

        stores
    }

    fn enter(&mut self, block: MirBlockId, source: &MirSourceAnchor, stores: &[(usize, bool)]) {
        if stores.is_empty() {
            return;
        }

        self.entries
            .entry(block)
            .or_default()
            .extend(stores.iter().map(|(flag, set)| (source.clone(), *flag, *set)));
    }

    fn store(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        flag: usize,
        set: bool,
        initialize: bool,
    ) -> Result<MirOperationId, MirCapacityError> {
        let kind = MirOperationKind::Store {
            kind: if initialize {
                MirStoreKind::Initialize
            } else {
                MirStoreKind::Assign
            },
            destination: flag_place(self.flags, flag, self.flag_type),
            value: MirOperand::Immediate {
                value: MirImmediateValue::Boolean(set),
                ty: self.flag_type,
            },
        };

        Ok(builder.push_operation(block, source.clone(), kind, None)?.operation())
    }

    /// Replaces an exit's candidates with its value ends, each the last effect of its own block.
    fn exit(&self, builder: &mut MirUnitBuilder, exit: &MirExitCleanup) -> Result<(), MirCapacityError> {
        let unit = self.unit;
        let candidates = exit.candidates();

        let (block, data) = unit
            .blocks_with_ids()
            .find(|(_, data)| data.operations().contains(&candidates[0]))
            .unwrap_or_else(|| panic!("cleanup candidate {:?} belongs to a block of {:?}", candidates[0], unit.key()));

        assert!(
            data.operations().ends_with(candidates),
            "the cleanup candidates {candidates:?} of {:?} end the effects of {block:?}",
            unit.key()
        );

        let mut shared = None;
        let mut sources = BTreeMap::new();

        for candidate in candidates {
            let operation = unit.operation(*candidate).expect("a candidate belongs to its body");

            let MirOperationKind::Cleanup { phase, place, collection } = operation.kind() else {
                panic!("cleanup candidate {candidate:?} of {:?} is a cleanup", unit.key());
            };

            assert!(
                place.projections().is_empty(),
                "cleanup candidate {candidate:?} ends a whole owner"
            );

            assert!(
                shared.is_none_or(|shared| shared == (phase, collection)),
                "the candidates of one exit share their phase and collection"
            );

            shared = Some((phase, collection));
            sources.insert(place.storage(), operation.source());
            builder.remove_operation(*candidate);
        }

        let (phase, collection) = shared.expect("an exit has a candidate");

        let (phase, collection) = (*phase, collection.clone());

        let operations = builder.block_operations(block).to_vec();

        let first = operations
            .iter()
            .position(|operation| *operation == candidates[0])
            .expect("the run stays in its block");

        let rest = operations[first + candidates.len()..].to_vec();

        builder.set_block_operations(block, operations[..first].to_vec());

        let terminator = builder.take_terminator(block);

        assert!(
            !reads_values(terminator.kind()),
            "the exit in {block:?} of {:?} continues in a new block, so its terminator reads no SSA value",
            unit.key()
        );

        let kind = builder.block_kind(block);
        let mut current = block;

        for end in exit.ends() {
            let source = (*sources
                .get(&end.place().storage())
                .unwrap_or_else(|| panic!("value end {end:?} belongs to an owner of its exit")))
            .clone();

            let next = builder.push_block(source.clone(), kind)?;

            let action = match end.flag() {
                Some(flag) => {
                    let action = builder.push_block(source.clone(), kind)?;

                    builder.set_terminator(
                        current,
                        source.clone(),
                        MirTerminatorKind::Branch {
                            condition: MirOperand::Copy(flag_place(self.flags, flag, self.flag_type)),
                            then_edge: MirEdge::new(action, []),
                            else_edge: MirEdge::new(next, []),
                        },
                    );

                    action
                }
                None => current,
            };

            let place = end.place().clone();

            assert!(
                phase == MirCleanupPhase::LifecycleResolution || !end.complete(),
                "only a lifecycle resolution can skip a complete finalizer step"
            );

            let operation = if end.complete() {
                MirOperationKind::Destroy {
                    collection: collection.clone(),
                    place,
                    abandoned: None,
                }
            } else {
                MirOperationKind::Cleanup { phase, place, collection: collection.clone() }
            };

            // A lifecycle resolution ends the value, so the flags of its place and the places inside it clear first.
            // Task cancellation only reaches into the value, which its lifecycle resolution ends later.
            if phase == MirCleanupPhase::LifecycleResolution {
                for (flag, set) in
                    self.stores(|visit| visit(end.place().storage(), end.place().projections(), MirPlaceEffect::End))
                {
                    self.store(builder, action, &source, flag, set, false)?;
                }
            }

            builder.push_operation(action, source.clone(), operation, None)?;
            builder.set_terminator(action, source, MirTerminatorKind::Goto(MirEdge::new(next, [])));

            current = next;
        }

        let mut operations = builder.block_operations(current).to_vec();

        operations.extend(rest);
        builder.set_block_operations(current, operations);
        builder.set_terminator(current, terminator.source().clone(), terminator.kind);

        Ok(())
    }
}

fn flag_place(flags: &[MirStorageId], flag: usize, flag_type: TypeId) -> MirPlace {
    MirPlace::new(flags[flag], [], flag_type)
}

fn predecessors(unit: &MirUnit, target: MirBlockId) -> usize {
    let mut count = 0;

    for block in unit.blocks() {
        block.terminator().kind().for_each_successor_edge(|successor| {
            count += usize::from(successor.target() == target);
        });
    }

    count
}

fn prepend(builder: &mut MirUnitBuilder, block: MirBlockId, mut operations: Vec<MirOperationId>) {
    let pushed = operations.len();
    let current = builder.block_operations(block);

    // The stores were appended to the block, so they move ahead of its existing effects.
    operations.extend_from_slice(&current[..current.len() - pushed]);
    builder.set_block_operations(block, operations);
}

fn reads_values(terminator: &MirTerminatorKind) -> bool {
    let mut reads = false;

    let mut check = |operand: &MirOperand| {
        operand.for_each_operand(|operand| reads |= matches!(operand, MirOperand::Value(_)));
    };

    terminator.for_each_input(&mut check);
    terminator.for_each_successor_edge(|successor| successor.arguments().iter().for_each(&mut check));

    reads
}

#[cfg(test)]
mod tests {
    use bray_symbols::TypeId;
    use bray_testing::test_bound_unit;

    use super::{MirCleanupPlan, MirExitCleanup, MirValueEnd, elaborate_cleanup};
    use crate::test_support::{test_other_type, test_target, test_type};
    use crate::{
        MirBlockId, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge, MirImmediateValue, MirOperand,
        MirOperationId, MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind,
        MirUnit, MirUnitBuilder, MirUnitKind,
    };

    struct Body {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        ty: TypeId,
        flag_type: TypeId,
    }

    impl Body {
        fn new() -> Self {
            let bound = test_bound_unit(51);

            Self {
                builder: MirUnitBuilder::for_bound(
                    bray_mir_construction::MirConstructionCapability::obtain(),
                    bound.identity(),
                    MirUnitKind::Synchronous,
                    test_target(),
                ),
                source: MirSourceAnchor::from(bound.key().source()),
                ty: test_type(),
                flag_type: test_other_type(),
            }
        }

        fn storage(&mut self, kind: MirStorageKind) -> MirPlace {
            let storage = self
                .builder
                .push_storage(self.source.clone(), kind, self.ty)
                .expect("storage fits");

            MirPlace::new(storage, [], self.ty)
        }

        fn block(&mut self) -> MirBlockId {
            self.builder
                .push_block(self.source.clone(), MirBlockKind::Ordinary)
                .expect("block fits")
        }

        fn push(&mut self, block: MirBlockId, kind: MirOperationKind) -> MirOperationId {
            self.builder
                .push_operation(block, self.source.clone(), kind, None)
                .expect("operation fits")
                .operation()
        }

        fn store(&mut self, block: MirBlockId, destination: &MirPlace, value: MirOperand) {
            let kind = MirStoreKind::Initialize;

            self.push(block, MirOperationKind::Store { kind, destination: destination.clone(), value });
        }

        fn candidate(&mut self, block: MirBlockId, phase: MirCleanupPhase, owner: &MirPlace) -> MirOperationId {
            let candidate = self.push(
                block,
                MirOperationKind::Cleanup { phase, place: owner.clone(), collection: None },
            );

            self.builder.mark_cleanup_candidate(block);

            candidate
        }

        fn end(&mut self, block: MirBlockId, kind: MirTerminatorKind) {
            self.builder.set_terminator(block, self.source.clone(), kind);
        }
    }

    const RETURN: MirTerminatorKind = MirTerminatorKind::Return { value: None, report: None };

    fn goto(target: MirBlockId) -> MirTerminatorKind {
        MirTerminatorKind::Goto(MirEdge::new(target, []))
    }

    /// Elaborates a body and returns it with the place of its one drop flag.
    fn elaborate(body: Body, entry: MirBlockId, plan: &MirCleanupPlan) -> (MirUnit, MirUnit, MirPlace) {
        let unit = body.builder.finish(entry);

        unit.validate().expect("the test body is valid");

        let capability = bray_mir_construction::MirConstructionCapability::obtain();
        let elaborated = elaborate_cleanup(capability, &unit, plan, body.flag_type).expect("the elaborated body fits");

        let (flag, _) = elaborated.storages_with_ids().last().expect("the flag is a new storage");

        (unit, elaborated, MirPlace::new(flag, [], body.flag_type))
    }

    /// Returns the kinds of a block's effects and its terminator.
    fn block(unit: &MirUnit, block: MirBlockId) -> (Vec<MirOperationKind>, MirTerminatorKind) {
        let data = unit.block(block).expect("the block belongs to the body");

        let operations = data
            .operations()
            .iter()
            .map(|operation| unit.operation(*operation).expect("a listed operation exists").kind().clone())
            .collect();

        (operations, data.terminator().kind().clone())
    }

    fn flag_store(flag: &MirPlace, set: bool, kind: MirStoreKind) -> MirOperationKind {
        MirOperationKind::Store {
            kind,
            destination: flag.clone(),
            value: MirOperand::Immediate {
                value: MirImmediateValue::Boolean(set),
                ty: flag.ty(),
            },
        }
    }

    fn successor(terminator: &MirTerminatorKind) -> MirBlockId {
        let MirTerminatorKind::Goto(edge) = terminator else {
            panic!("expected a goto, found {terminator:?}");
        };

        edge.target()
    }

    #[test]
    fn an_exit_ends_its_values_in_order_and_runs_a_flagged_end_only_while_its_flag_is_set() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [kept, maybe, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let [entry, moving, exit] = [body.block(), body.block(), body.block()];

        body.store(entry, &kept, MirOperand::Copy(parameter.clone()));
        body.store(entry, &maybe, MirOperand::Copy(parameter.clone()));

        body.end(
            entry,
            MirTerminatorKind::Branch {
                condition: MirOperand::Copy(parameter),
                then_edge: MirEdge::new(moving, []),
                else_edge: MirEdge::new(exit, []),
            },
        );

        body.store(moving, &sink, MirOperand::Move(maybe.clone()));
        body.end(moving, goto(exit));

        let phase = MirCleanupPhase::LifecycleResolution;

        let candidates = [
            body.candidate(exit, phase, &kept),
            body.candidate(exit, phase, &maybe),
        ];

        body.end(exit, RETURN);

        let plan = MirCleanupPlan::new(
            [MirExitCleanup::new(
                candidates,
                [
                    MirValueEnd::new(maybe.clone(), Some(0), false),
                    MirValueEnd::new(kept.clone(), None, true),
                ],
            )],
            [maybe.clone()],
        );

        let (_, elaborated, flag) = elaborate(body, entry, &plan);

        let (operations, _) = block(&elaborated, entry);

        assert_eq!(operations[0], flag_store(&flag, false, MirStoreKind::Initialize));
        assert_eq!(operations[3], flag_store(&flag, true, MirStoreKind::Assign));
        assert_eq!(block(&elaborated, moving).0[1], flag_store(&flag, false, MirStoreKind::Assign));

        let (operations, terminator) = block(&elaborated, exit);

        let MirTerminatorKind::Branch { condition, then_edge, else_edge } = terminator else {
            panic!("the flagged end is guarded, found {terminator:?}");
        };

        assert!(operations.is_empty());
        assert_eq!(condition, MirOperand::Copy(flag.clone()));

        let (operations, terminator) = block(&elaborated, then_edge.target());

        assert_eq!(
            operations,
            [
                flag_store(&flag, false, MirStoreKind::Assign),
                MirOperationKind::Cleanup { phase, place: maybe, collection: None },
            ]
        );

        assert_eq!(successor(&terminator), else_edge.target());

        let (operations, terminator) = block(&elaborated, else_edge.target());

        assert_eq!(
            operations,
            [MirOperationKind::Destroy { collection: None, place: kept, abandoned: None }]
        );

        assert_eq!(block(&elaborated, successor(&terminator)), (Vec::new(), RETURN));
    }

    #[test]
    fn a_move_on_one_branch_edge_clears_the_flag_where_that_edge_arrives() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [owner, gone] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let [entry, moving, staying, exit] = [body.block(), body.block(), body.block(), body.block()];

        let moved = body
            .builder
            .push_block_parameter(moving, body.source.clone(), body.ty)
            .expect("parameter fits");

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));

        body.end(
            entry,
            MirTerminatorKind::Branch {
                condition: MirOperand::Copy(parameter),
                then_edge: MirEdge::new(moving, [MirOperand::Move(owner.clone())]),
                else_edge: MirEdge::new(staying, []),
            },
        );

        body.store(moving, &gone, MirOperand::Value(moved));
        body.end(moving, goto(exit));
        body.end(staying, goto(exit));

        let phase = MirCleanupPhase::LifecycleResolution;

        let candidates = [
            body.candidate(exit, phase, &owner),
            body.candidate(exit, phase, &gone),
        ];

        body.end(exit, RETURN);

        let plan = MirCleanupPlan::new(
            [MirExitCleanup::new(
                candidates,
                [MirValueEnd::new(owner.clone(), Some(0), false)],
            )],
            [owner],
        );

        let (unit, elaborated, flag) = elaborate(body, entry, &plan);

        assert_eq!(block(&elaborated, moving).0[0], flag_store(&flag, false, MirStoreKind::Assign));
        assert!(block(&elaborated, staying).0.is_empty());

        assert_eq!(
            elaborated.operations().len(),
            unit.operations().len() - candidates.len() + 5,
            "two candidates become one end, and the flag gets four stores"
        );
    }

    #[test]
    fn a_flagged_task_cancellation_keeps_its_phase_and_its_flag() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [owner, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let [entry, moving, exit] = [body.block(), body.block(), body.block()];

        let broadcast = body
            .builder
            .push_block(body.source.clone(), MirBlockKind::CleanupBroadcast)
            .expect("fits");

        let resolution = body
            .builder
            .push_block(body.source.clone(), MirBlockKind::LifecycleResolution)
            .expect("fits");

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));

        body.end(
            entry,
            MirTerminatorKind::Branch {
                condition: MirOperand::Copy(parameter),
                then_edge: MirEdge::new(moving, []),
                else_edge: MirEdge::new(exit, []),
            },
        );

        body.store(moving, &sink, MirOperand::Move(owner.clone()));
        body.end(moving, goto(exit));

        let phase = MirCleanupPhase::TaskCancellation;

        body.end(
            exit,
            MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(phase, MirEdge::new(broadcast, []))),
        );

        let candidate = body.candidate(broadcast, phase, &owner);
        let lifecycle = MirCleanupPhase::LifecycleResolution;

        body.end(
            broadcast,
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(lifecycle, MirEdge::new(resolution, []))),
        );

        body.end(resolution, RETURN);

        let plan = MirCleanupPlan::new(
            [MirExitCleanup::new(
                [candidate],
                [MirValueEnd::new(owner.clone(), Some(0), false)],
            )],
            [owner.clone()],
        );

        let (_, elaborated, flag) = elaborate(body, entry, &plan);

        let (_, terminator) = block(&elaborated, broadcast);

        let MirTerminatorKind::Branch { then_edge, .. } = terminator else {
            panic!("the flagged cancellation is guarded, found {terminator:?}");
        };

        assert_eq!(
            block(&elaborated, then_edge.target()).0,
            [MirOperationKind::Cleanup { phase, place: owner, collection: None }],
            "task cancellation leaves the flag to the lifecycle resolution that ends the value"
        );

        assert_eq!(
            block(&elaborated, entry).0[0],
            flag_store(&flag, false, MirStoreKind::Initialize)
        );
    }
}
