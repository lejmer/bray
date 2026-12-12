use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::BorrowKind;

use crate::{
    MirBlockId, MirBlockKind, MirCleanupCollection, MirCleanupPhase, MirEdge, MirMemoryOperation, MirOperand,
    MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind, MirSourceAnchor,
    MirStorageId, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
};

use super::super::{MirCapacityError, MirReverseLoop};
use super::flags::{FlagMatch, FlagStore, flag_type, match_flag};
use super::plan::{MirCleanupPlan, MirCleanupScalars, MirElementEnds, MirEndAction, MirExitCleanup, MirValueEnd};

/// Applies a cleanup plan to a checked body.
///
/// The plan replaces every cleanup candidate of the body. Each exit's candidates must be consecutive cleanups of one
/// phase, of different storages, at the end of their block's effects, and the block's terminator must read no SSA
/// value, so the exit can continue in a new block. Each value end becomes the last effect of its own block, in the
/// exit's phase and collection. A lifecycle end runs its action: the cleanup phase, a destruction, or a storage release.
/// An array that ends by its elements runs the ends of each element in a loop, from the last element to the first. A
/// flagged end runs only on the branch where its drop flag entry is set.
///
/// Each drop flag starts set for a parameter's value and clear otherwise, with one entry for each element below an
/// array, and follows every effect on its place or a place around it. An effect that selects an element at a run-time
/// index first copies the index, so its flag store reaches the element the effect reached. The checked body no longer
/// states which places its pointers address, so later passes may forward or drop an owner freely.
///
/// # Errors
///
/// Returns an error when a new block, storage, value or operation does not fit its identity space.
pub fn elaborate_cleanup(
    capability: MirConstructionCapability,
    unit: &MirUnit,
    plan: &MirCleanupPlan,
    scalars: &MirCleanupScalars,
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
        .map(|flag| {
            let storage = unit
                .storage(flag.storage())
                .unwrap_or_else(|| panic!("drop flag {flag:?} names a storage of {:?}", unit.key()));

            builder.push_storage(
                storage.source().clone(),
                MirStorageKind::Temporary,
                flag_type(flag, scalars.flag),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut elaboration = Elaboration {
        unit,
        plan,
        scalars,
        flags: &flags,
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
    scalars: &'plan MirCleanupScalars,
    flags: &'plan [MirStorageId],
    /// Stores that a block receives from its only predecessor, or the entry block's first stores.
    entries: BTreeMap<MirBlockId, Vec<FlagStore>>,
}

/// One place effect, as an operation, terminator or edge visits it.
type Effect = (MirStorageId, Vec<MirProjection>, MirPlaceEffect);

/// What every end of one exit shares.
struct ExitContext {
    phase: MirCleanupPhase,
    collection: Option<Box<MirCleanupCollection>>,
    kind: MirBlockKind,
}

impl Elaboration<'_> {
    /// Adds the stores that keep each drop flag up to date.
    ///
    /// Control leaves a block only at its terminator, so a flag matters only where a block ends. Each block applies the
    /// stores its effects need after its other effects, in effect order. The outcome check of a call must follow the
    /// call, so such a block hands its stores to each successor, which has no other predecessor. The entry block first
    /// sets each flag: set for a parameter's value, clear otherwise.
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
            .zip(self.flags)
            .map(|(flag, storage)| {
                let owner = self.unit.storage(flag.storage()).expect("a flag names a body storage");

                let Some(FlagMatch::Covers { entries, below }) =
                    match_flag(flag, *storage, self.scalars.flag, (flag.storage(), &[]))
                else {
                    unreachable!("a flag's storage covers its place");
                };

                FlagStore {
                    source: owner.source().clone(),
                    entries,
                    below,
                    set: matches!(owner.kind(), MirStorageKind::Parameter(_)),
                    initialize: true,
                }
            })
            .collect();

        self.entries.insert(entry, initial);

        for block in self.handoff_order() {
            let data = self.unit.block(block).expect("the order lists blocks of the body");
            let terminator = data.terminator();
            let mut stores = self.entries.remove(&block).unwrap_or_default();
            let mut operations = Vec::new();
            let mut copies = Copies::default();

            for operation in data.operations() {
                if candidates.contains(operation) {
                    continue;
                }

                let effect = self.unit.operation(*operation).expect("a block lists operations of its body");
                let effects = collect(|visit| effect.kind().for_each_place_effect(visit));

                self.stores(builder, block, effect.source(), &effects, &mut stores, &mut copies)?;

                operations.push(*operation);
            }

            let effects = collect(|visit| terminator.kind().for_each_place_effect(visit));

            self.stores(builder, block, terminator.source(), &effects, &mut stores, &mut copies)?;

            let mut successors = Vec::new();

            terminator.kind().for_each_successor_edge(|successor| {
                successors.push((successor.target(), collect(|visit| successor.for_each_place_effect(visit))));
            });

            let mut edges = Vec::new();

            for (target, effects) in successors {
                let mut edge = Vec::new();

                self.stores(builder, block, terminator.source(), &effects, &mut edge, &mut copies)?;
                edges.push((target, edge));
            }

            operations.extend(copies.operations);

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

            if !hands_off {
                for store in &stores {
                    operations.extend(store.push(builder, block, self.scalars.flag)?);
                }
            }

            // The exit's candidates end the block's effects and follow its stores.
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

    /// Appends the flag stores that the effects need, in effect order. An effect that selects an element at a run-time
    /// index has its stores read a copy of the index, which `copies` takes at the end of the block.
    fn stores(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        effects: &[Effect],
        stores: &mut Vec<FlagStore>,
        copies: &mut Copies,
    ) -> Result<(), MirCapacityError> {
        for (storage, projections, effect) in effects {
            assert!(
                matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(BorrowKind::Shared))
                    || !copies.read.contains(storage),
                "{storage:?} changes after an element effect at its index in {block:?} of {:?}, but the effect's flag store \
                 reads the index at the end of the block",
                self.unit.key()
            );

            let set = match effect {
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign => true,
                MirPlaceEffect::Move | MirPlaceEffect::End => false,
                MirPlaceEffect::Read | MirPlaceEffect::Borrow(_) | MirPlaceEffect::Update => continue,
            };

            let mut shared = Vec::new();

            for (flag, storage_of_flag) in self.plan.flags().iter().zip(self.flags) {
                let Some(FlagMatch::Covers { entries, below }) =
                    match_flag(flag, *storage_of_flag, self.scalars.flag, (*storage, projections))
                else {
                    continue;
                };

                let entries = copies.copy_indices(builder, block, source, entries, &mut shared)?;

                stores.push(FlagStore {
                    source: source.clone(),
                    entries,
                    below,
                    set,
                    initialize: false,
                });
            }
        }

        Ok(())
    }

    /// Returns the stores that clear the flags of a place that ends and of the places inside it.
    fn clears(&self, source: &MirSourceAnchor, place: &MirPlace) -> Vec<FlagStore> {
        self.plan
            .flags()
            .iter()
            .zip(self.flags)
            .filter_map(|(flag, storage)| {
                match match_flag(flag, *storage, self.scalars.flag, (place.storage(), place.projections())) {
                    Some(FlagMatch::Covers { entries, below }) => Some(FlagStore {
                        source: source.clone(),
                        entries,
                        below,
                        set: false,
                        initialize: false,
                    }),
                    Some(FlagMatch::Inside { .. }) | None => None,
                }
            })
            .collect()
    }

    /// Returns the flag entry that decides the end of `place`: the flag of the place itself, or of a place around it.
    fn entry(&self, flag: usize, place: &MirPlace) -> MirPlace {
        let steps = self.plan.flags()[flag].steps().len();

        match match_flag(
            &self.plan.flags()[flag],
            self.flags[flag],
            self.scalars.flag,
            (place.storage(), place.projections()),
        ) {
            Some(FlagMatch::Covers { entries, below }) if below.is_empty() && place.projections().len() == steps => {
                entries
            }
            Some(FlagMatch::Inside { entry }) => entry,
            _ => panic!("drop flag {flag} decides the end of {place:?}, so it follows that place or a place around it"),
        }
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

        let context = ExitContext {
            phase: *phase,
            collection: collection.clone(),
            kind: builder.block_kind(block),
        };

        let mut current = block;

        for end in exit.ends() {
            let source = (*sources
                .get(&end.place().storage())
                .unwrap_or_else(|| panic!("value end {end:?} belongs to an owner of its exit")))
            .clone();

            current = self.end(builder, current, &source, &context, None, end)?;
        }

        let mut operations = builder.block_operations(current).to_vec();

        operations.extend(rest);
        builder.set_block_operations(current, operations);
        builder.set_terminator(current, terminator.source().clone(), terminator.kind);

        Ok(())
    }

    /// Adds one value end at the end of `current` and returns the block that follows it. Inside an element loop, `base`
    /// is the element the end's place starts at.
    fn end(
        &self,
        builder: &mut MirUnitBuilder,
        current: MirBlockId,
        source: &MirSourceAnchor,
        context: &ExitContext,
        base: Option<&MirPlace>,
        end: &MirValueEnd,
    ) -> Result<MirBlockId, MirCapacityError> {
        let place = match base {
            Some(element) => MirPlace::new(
                element.storage(),
                element.projections().iter().chain(end.place().projections()).cloned(),
                end.place().ty(),
            ),
            None => end.place().clone(),
        };

        let next = builder.push_block(source.clone(), context.kind)?;

        let action = match end.flag() {
            Some(flag) => {
                let action = builder.push_block(source.clone(), context.kind)?;

                builder.set_terminator(
                    current,
                    source.clone(),
                    MirTerminatorKind::Branch {
                        condition: MirOperand::Copy(self.entry(flag, &place)),
                        then_edge: MirEdge::new(action, []),
                        else_edge: MirEdge::new(next, []),
                    },
                );

                action
            }
            None => current,
        };

        let lifecycle = context.phase == MirCleanupPhase::LifecycleResolution;

        // A lifecycle resolution ends the value, so the flags of its place and the places inside it clear first. Task
        // cancellation only reaches into the value, which its lifecycle resolution ends later. An array that ends by its
        // elements clears what its element ends leave once they ran.
        let after = match end.action() {
            MirEndAction::Elements(elements) => {
                let continuation = self.elements(builder, action, source, context, &place, elements)?;

                if lifecycle {
                    for store in self.clears(source, &place) {
                        store.push(builder, continuation, self.scalars.flag)?;
                    }
                }

                continuation
            }
            single => {
                assert!(
                    lifecycle || *single == MirEndAction::Cleanup,
                    "only a lifecycle resolution can skip a finalizer step or release storage alone"
                );

                let collection = context.collection.clone();
                let phase = context.phase;

                let operation = match single {
                    MirEndAction::Cleanup => MirOperationKind::Cleanup { phase, place: place.clone(), collection },
                    MirEndAction::Destroy => {
                        MirOperationKind::Destroy { collection, place: place.clone(), abandoned: None }
                    }
                    MirEndAction::ReleaseStorage => {
                        MirOperationKind::ReleaseOwnedStorage { place: place.clone(), collection }
                    }
                    MirEndAction::Elements(_) => unreachable!("element ends run in their own loop"),
                };

                if lifecycle {
                    for store in self.clears(source, &place) {
                        store.push(builder, action, self.scalars.flag)?;
                    }
                }

                builder.push_operation(action, source.clone(), operation, None)?;

                action
            }
        };

        builder.set_terminator(after, source.clone(), MirTerminatorKind::Goto(MirEdge::new(next, [])));

        Ok(next)
    }

    /// Runs the ends of each element of `array`, from the last element to the first, and returns the block after the
    /// loop.
    fn elements(
        &self,
        builder: &mut MirUnitBuilder,
        start: MirBlockId,
        source: &MirSourceAnchor,
        context: &ExitContext,
        array: &MirPlace,
        elements: &MirElementEnds,
    ) -> Result<MirBlockId, MirCapacityError> {
        let length_type = builder.operand_type(&self.scalars.zero);

        let borrowed = builder.push_operation(
            start,
            source.clone(),
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place: array.clone() },
            Some(elements.borrow()),
        )?;

        let length = builder.push_operation(
            start,
            source.clone(),
            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                CheckedMemoryOperationKind::SequenceLength,
                [MirOperand::Value(
                    borrowed.result().expect("a borrow publishes its value"),
                )],
                [elements.borrow()],
                Some(length_type),
            ))),
            Some(length_type),
        )?;

        let length = MirOperand::Value(length.result().expect("a sequence length publishes its value"));

        let elements_loop = MirReverseLoop::new(
            builder,
            start,
            source,
            length,
            self.scalars.flag,
            [self.scalars.zero.clone(), self.scalars.one.clone()],
            None,
        )?;

        let element = array.project(
            MirProjectionKind::Index(MirOperand::Copy(elements_loop.counter.clone())),
            elements.element(),
        );

        let mut current = elements_loop.body;

        for end in elements.ends() {
            current = self.end(builder, current, source, context, Some(&element), end)?;
        }

        elements_loop.close(builder, current, source, None);

        Ok(elements_loop.continuation)
    }
}

/// Collects the place effects that `visit` reports.
fn collect(visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect))) -> Vec<Effect> {
    let mut effects = Vec::new();

    visit(&mut |storage, projections, effect| effects.push((storage, projections.to_vec(), effect)));

    effects
}

/// The copies of run-time indices that the flag stores of one block read.
///
/// A block lists its operations in the unit's order, so a copy can only follow the block's own effects. It still reads
/// the index the effect read, because no later effect of the block may change the index.
#[derive(Default)]
struct Copies {
    /// The operations that take the copies, in order.
    operations: Vec<MirOperationId>,
    /// The storages whose value a copy reads.
    read: BTreeSet<MirStorageId>,
}

impl Copies {
    /// Replaces each run-time index of `entries` with a copy that a new temporary takes at the end of the block.
    /// `shared` gives the stores of one effect one copy of each index.
    fn copy_indices(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        entries: MirPlace,
        shared: &mut Vec<(MirOperand, MirOperand)>,
    ) -> Result<MirPlace, MirCapacityError> {
        let varies =
            |operand: &MirOperand| matches!(operand, MirOperand::Copy(_) | MirOperand::Move(_) | MirOperand::Value(_));

        if !entries
            .projections()
            .iter()
            .any(|projection| matches!(projection.kind(), MirProjectionKind::Index(index) if varies(index)))
        {
            return Ok(entries);
        }

        let mut projections = Vec::with_capacity(entries.projections().len());

        for projection in entries.projections() {
            let kind = match projection.kind() {
                MirProjectionKind::Index(index) if varies(index) => {
                    let copy = match shared.iter().find(|(original, _)| original == index) {
                        Some((_, copy)) => copy.clone(),
                        None => {
                            let copy = self.copy(builder, block, source, index)?;

                            shared.push((index.clone(), copy.clone()));

                            copy
                        }
                    };

                    MirProjectionKind::Index(copy)
                }
                other => other.clone(),
            };

            projections.push(MirProjection::new(kind, projection.source_type(), projection.result_type()));
        }

        Ok(MirPlace::new(entries.storage(), projections, entries.ty()))
    }

    fn copy(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        index: &MirOperand,
    ) -> Result<MirOperand, MirCapacityError> {
        let ty = builder.operand_type(index);
        let storage = builder.push_storage(source.clone(), MirStorageKind::Temporary, ty)?;
        let destination = MirPlace::new(storage, [], ty);

        let value = match index {
            MirOperand::Copy(place) | MirOperand::Move(place) => {
                self.read.insert(place.storage());

                MirOperand::Copy(place.clone())
            }
            other => other.clone(),
        };

        let store = builder.push_operation(
            block,
            source.clone(),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: destination.clone(),
                value,
            },
            None,
        )?;

        self.operations.push(store.operation());

        Ok(MirOperand::Copy(destination))
    }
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
