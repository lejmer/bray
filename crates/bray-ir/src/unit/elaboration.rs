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

/// What the end of a value runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MirEndAction {
    /// The exit's cleanup phase of the whole value.
    Cleanup,
    /// Only the destruction, because the value's finalizer step has nothing to do.
    Destroy,
    /// Only the release of an owned indirection's storage, because its target was moved out.
    ReleaseStorage,
}

/// The end of one value at a scope exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirValueEnd {
    place: MirPlace,
    flag: Option<usize>,
    action: MirEndAction,
}

impl MirValueEnd {
    /// Creates the end of the value in `place`. A flagged value ends only where its drop flag says it holds one.
    pub const fn new(place: MirPlace, flag: Option<usize>, action: MirEndAction) -> Self {
        Self { place, flag, action }
    }

    /// Returns the place whose value ends.
    pub const fn place(&self) -> &MirPlace {
        &self.place
    }

    /// Returns the index of the drop flag that decides the end at run time, if any.
    pub const fn flag(&self) -> Option<usize> {
        self.flag
    }

    /// Returns what the end runs.
    pub const fn action(&self) -> MirEndAction {
        self.action
    }
}

/// Applies a cleanup plan to a checked body.
///
/// The plan replaces every cleanup candidate of the body. Each exit's candidates must be consecutive cleanups of one phase, of different storages, at the end of their block's effects, and
/// the block's terminator must read no SSA value, so the exit can continue in a new block. Each value end becomes the
/// last effect of its own block, in the exit's phase and collection. A lifecycle end runs its action: the cleanup phase, a destruction, or a storage release. A flagged end runs only on the branch where its drop flag is set. Each drop flag is a
/// boolean of `flag_type` that starts set for a parameter's value and clear otherwise, and follows every effect on its
/// place or a place around it. The checked body no longer states which places its pointers address, so later passes may
/// forward or drop an owner freely.
pub fn elaborate_cleanup(
    capability: MirConstructionCapability,
    unit: &MirUnit,
    plan: &MirCleanupPlan,
    flag_type: TypeId,
) -> Result<MirUnit, MirCapacityError> {
    let mut builder = MirUnitBuilder::for_expansion(capability, unit);

    builder.forget_addresses();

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
    /// Stores that a block receives from its only predecessor, or the entry block's first stores.
    entries: BTreeMap<MirBlockId, Vec<FlagStore>>,
}

/// One store of a drop flag.
#[derive(Clone)]
struct FlagStore {
    source: MirSourceAnchor,
    flag: usize,
    set: bool,
    initialize: bool,
}

impl Elaboration<'_> {
    /// Adds the stores that keep each drop flag up to date.
    ///
    /// Control leaves a block only at its terminator, so a flag matters only where a block ends. Each block applies the
    /// stores its effects need after its other effects, in effect order, which keeps its operations in the unit's order.
    /// The outcome check of a call must follow the call, so such a block hands its stores to each successor, which has
    /// no other predecessor. The entry block first sets each flag: set for a parameter's value, clear otherwise.
    fn place_flags(
        &mut self,
        builder: &mut MirUnitBuilder,
        candidates: &BTreeSet<MirOperationId>,
    ) -> Result<(), MirCapacityError> {
        if self.flags.is_empty() {
            return Ok(());
        }

        let entry = self.unit.entry();

        assert_eq!(
            predecessors(self.unit, entry),
            0,
            "the entry block of {:?} has no predecessor",
            self.unit.key()
        );

        let initial = self
            .plan
            .flags()
            .iter()
            .enumerate()
            .map(|(flag, place)| {
                let storage = self.unit.storage(place.storage()).expect("a flag place names a body storage");
                let set = matches!(storage.kind(), MirStorageKind::Parameter(_));

                FlagStore {
                    source: storage.source().clone(),
                    flag,
                    set,
                    initialize: true,
                }
            })
            .collect();

        self.entries.insert(entry, initial);

        for block in self.handoff_order() {
            let data = self.unit.block(block).expect("the order lists blocks of the body");
            let terminator = data.terminator();
            let mut stores = self.entries.remove(&block).unwrap_or_default();

            for operation in data.operations() {
                if !candidates.contains(operation) {
                    let effect = self.unit.operation(*operation).expect("a block lists operations of its body");

                    self.stores(effect.source(), &mut stores, |visit| effect.kind().for_each_place_effect(visit));
                }
            }

            self.stores(terminator.source(), &mut stores, |visit| {
                terminator.kind().for_each_place_effect(visit)
            });

            let mut edges = Vec::new();

            terminator.kind().for_each_successor_edge(|successor| {
                let mut edge = Vec::new();

                self.stores(terminator.source(), &mut edge, |visit| successor.for_each_place_effect(visit));
                edges.push((successor.target(), edge));
            });

            if let [(_, edge)] = edges.as_mut_slice() {
                // With one successor, the edge's effects happen whenever the block ends.
                stores.append(edge);
            }

            let hands_off = matches!(terminator.kind(), MirTerminatorKind::CheckCallOutcome { .. });

            if edges.len() > 1 || hands_off {
                for (target, mut edge) in edges {
                    if hands_off {
                        edge.splice(0..0, stores.iter().cloned());
                    }

                    if edge.is_empty() {
                        continue;
                    }

                    assert_eq!(
                        predecessors(self.unit, target),
                        1,
                        "drop flag stores entering {target:?} in {:?} need a block with one predecessor",
                        self.unit.key()
                    );

                    self.entries.entry(target).or_default().extend(edge);
                }
            }

            if hands_off {
                continue;
            }

            let pushed = stores
                .into_iter()
                .map(|store| self.store(builder, block, &store))
                .collect::<Result<Vec<_>, _>>()?;

            // The exit's candidates end the block's effects and follow its stores.
            let mut operations = data
                .operations()
                .iter()
                .copied()
                .filter(|operation| !candidates.contains(operation))
                .collect::<Vec<_>>();

            operations.extend(pushed);

            operations.extend(
                data.operations()
                    .iter()
                    .copied()
                    .filter(|operation| candidates.contains(operation)),
            );

            builder.set_block_operations(block, operations);
        }

        assert!(
            self.entries.is_empty(),
            "every block that receives drop flag stores in {:?} is visited after the block that hands them off",
            self.unit.key()
        );

        Ok(())
    }

    /// Orders the blocks so that a block that receives stores from its only predecessor comes after it: depth first from
    /// each block without predecessors, then the rest.
    fn handoff_order(&self) -> Vec<MirBlockId> {
        let blocks = self.unit.blocks_with_ids().map(|(block, _)| block).collect::<Vec<_>>();
        let mut visited = BTreeSet::new();
        let mut order = Vec::with_capacity(blocks.len());

        let roots = blocks
            .iter()
            .copied()
            .filter(|block| predecessors(self.unit, *block) == 0)
            .chain(blocks.iter().copied());

        for root in roots {
            let mut pending = vec![root];

            while let Some(block) = pending.pop() {
                if !visited.insert(block) {
                    continue;
                }

                order.push(block);

                let terminator = self.unit.block(block).expect("a successor is a block of the body").terminator();
                let mut successors = Vec::new();

                terminator
                    .kind()
                    .for_each_successor_edge(|successor| successors.push(successor.target()));

                pending.extend(successors.into_iter().rev());
            }
        }

        order
    }

    /// Appends the flag stores that the visited effects need, in effect order.
    fn stores(
        &self,
        source: &MirSourceAnchor,
        stores: &mut Vec<FlagStore>,
        effects: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)),
    ) {
        effects(&mut |storage, projections, effect| {
            let set = match effect {
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign => true,
                MirPlaceEffect::Move | MirPlaceEffect::End => false,
                MirPlaceEffect::Read | MirPlaceEffect::Borrow(_) | MirPlaceEffect::Update => return,
            };

            for (flag, place) in self.plan.flags().iter().enumerate() {
                if place.storage() == storage && place.projections().starts_with(projections) {
                    stores.push(FlagStore {
                        source: source.clone(),
                        flag,
                        set,
                        initialize: false,
                    });
                }
            }
        });
    }

    fn store(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        store: &FlagStore,
    ) -> Result<MirOperationId, MirCapacityError> {
        let kind = MirOperationKind::Store {
            kind: if store.initialize {
                MirStoreKind::Initialize
            } else {
                MirStoreKind::Assign
            },
            destination: flag_place(self.flags, store.flag, self.flag_type),
            value: MirOperand::Immediate {
                value: MirImmediateValue::Boolean(store.set),
                ty: self.flag_type,
            },
        };

        Ok(builder.push_operation(block, store.source.clone(), kind, None)?.operation())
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
                shared.is_none_or(|shared| shared == (phase, collection)),
                "the candidates of one exit share their phase and collection"
            );

            shared = Some((phase, collection));

            assert!(
                sources.insert(place.storage(), operation.source()).is_none(),
                "the candidates of one exit end different storages"
            );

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
                phase == MirCleanupPhase::LifecycleResolution || end.action() == MirEndAction::Cleanup,
                "only a lifecycle resolution can skip a finalizer step or release storage alone"
            );

            let collection = collection.clone();

            let operation = match end.action() {
                MirEndAction::Cleanup => MirOperationKind::Cleanup { phase, place, collection },
                MirEndAction::Destroy => MirOperationKind::Destroy { collection, place, abandoned: None },
                MirEndAction::ReleaseStorage => MirOperationKind::ReleaseOwnedStorage { place, collection },
            };

            // A lifecycle resolution ends the value, so the flags of its place and the places inside it clear first.
            // Task cancellation only reaches into the value, which its lifecycle resolution ends later.
            if phase == MirCleanupPhase::LifecycleResolution {
                let mut stores = Vec::new();

                self.stores(&source, &mut stores, |visit| {
                    visit(end.place().storage(), end.place().projections(), MirPlaceEffect::End);
                });

                for store in &stores {
                    self.store(builder, action, store)?;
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

    use super::{MirCleanupPlan, MirEndAction, MirExitCleanup, MirValueEnd, elaborate_cleanup};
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

        // Interface encoding and reconstruction rebuild each block from the unit's operation order.
        for (block, data) in elaborated.blocks_with_ids() {
            assert!(
                data.operations().is_sorted(),
                "{block:?} lists its operations in the unit's order: {:?}",
                data.operations()
            );
        }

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
                    MirValueEnd::new(maybe.clone(), Some(0), MirEndAction::Cleanup),
                    MirValueEnd::new(kept.clone(), None, MirEndAction::Destroy),
                ],
            )],
            [maybe.clone()],
        );

        let (_, elaborated, flag) = elaborate(body, entry, &plan);

        let (operations, _) = block(&elaborated, entry);

        // Each block's stores follow its own effects: the flag starts clear, then the store to `maybe` sets it.
        assert_eq!(
            operations[2..],
            [
                flag_store(&flag, false, MirStoreKind::Initialize),
                flag_store(&flag, true, MirStoreKind::Assign),
            ]
        );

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
    fn an_elaborated_body_keeps_its_blocks_through_reconstruction() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [owner, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let [entry, moving, exit] = [body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Copy(parameter.clone()));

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

        let candidate = body.candidate(exit, MirCleanupPhase::LifecycleResolution, &owner);

        body.end(exit, RETURN);

        let plan = MirCleanupPlan::new(
            [MirExitCleanup::new(
                [candidate],
                [MirValueEnd::new(
                    owner.clone(),
                    Some(0),
                    MirEndAction::Cleanup,
                )],
            )],
            [owner],
        );

        let (_, elaborated, _) = elaborate(body, entry, &plan);

        let capability = bray_mir_construction::MirConstructionCapability::obtain();

        let (reconstructed, mappings) =
            crate::reconstruct_reachable(capability, &elaborated).expect("the reconstructed body fits");

        for (id, _) in elaborated.blocks_with_ids() {
            let mapped = mappings.block(id).expect("every elaborated block is reachable");

            assert_eq!(block(&reconstructed, mapped), block(&elaborated, id));
        }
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
                [MirValueEnd::new(
                    owner.clone(),
                    Some(0),
                    MirEndAction::Cleanup,
                )],
            )],
            [owner],
        );

        let (unit, elaborated, flag) = elaborate(body, entry, &plan);

        assert_eq!(block(&elaborated, moving).0[1], flag_store(&flag, false, MirStoreKind::Assign));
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
                [MirValueEnd::new(
                    owner.clone(),
                    Some(0),
                    MirEndAction::Cleanup,
                )],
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
            block(&elaborated, entry).0[1..],
            [
                flag_store(&flag, false, MirStoreKind::Initialize),
                flag_store(&flag, true, MirStoreKind::Assign),
            ]
        );
    }
}
