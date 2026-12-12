use std::collections::{BTreeMap, BTreeSet};

use bray_mir_construction::MirConstructionCapability;
use bray_symbols::BorrowKind;

use crate::{
    MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection,
    MirProjectionKind, MirSourceAnchor, MirStorageId, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit,
    MirUnitBuilder,
};

use super::super::MirCapacityError;
use super::flags::{FlagMatch, FlagStore, flag_type, match_flag};
use super::plan::{MirCleanupPlan, MirCleanupScalars};

/// Applies a cleanup plan to a checked body.
///
/// The plan replaces every cleanup candidate of the body. Each exit's candidates must be consecutive cleanups of one
/// phase, of different storages, at the end of their block's effects, and the block's terminator must read no SSA
/// value, so the exit can continue in a new block. Each value end becomes the last effect of its own block, in the
/// exit's phase and collection. A lifecycle end runs its action: the cleanup phase, a destruction, or a storage release.
/// An array that ends by its elements runs the ends of each element in a loop, from the last element to the first. Parts
/// that exist only where a value matches a pattern end on the matched edge of a test of that pattern. A flagged end runs
/// only on the branch where its drop flag entry is set.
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
pub(super) struct Elaboration<'plan> {
    pub(super) unit: &'plan MirUnit,
    pub(super) plan: &'plan MirCleanupPlan,
    pub(super) scalars: &'plan MirCleanupScalars,
    /// The storage of each drop flag of the plan.
    pub(super) flags: &'plan [MirStorageId],
    /// Stores that a block receives from its only predecessor, or the entry block's first stores.
    entries: BTreeMap<MirBlockId, Vec<FlagStore>>,
}

/// One place effect, as an operation, terminator or edge visits it.
type Effect = (MirStorageId, Vec<MirProjection>, MirPlaceEffect);

impl Elaboration<'_> {
    /// Adds the stores that keep each drop flag up to date.
    ///
    /// Control leaves a block at its terminator, so a flag matters where a block ends. Each block applies the stores its
    /// effects need after its other effects, in effect order. A cleanup that can suspend the frame lets the frame's
    /// broadcast read the flags earlier, so it ends its block and follows the stores. An exit's candidates meet this,
    /// because each end clears its flags first and has a block of its own. The outcome check of a call must follow the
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
                    set: matches!(
                        owner.kind(),
                        MirStorageKind::Parameter(_) | MirStorageKind::BorrowedParameter(_)
                    ),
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
            let mut suspended = None;

            for operation in data.operations() {
                if candidates.contains(operation) {
                    continue;
                }

                assert!(
                    suspended.is_none(),
                    "{operation:?} in {block:?} of {:?} follows a cleanup that can suspend and needs drop flags stored",
                    self.unit.key()
                );

                let effect = self.unit.operation(*operation).expect("a block lists operations of its body");
                let effects = collect(|visit| effect.kind().for_each_place_effect(visit));

                self.stores(builder, block, effect.source(), &effects, &mut stores, &mut copies)?;

                let mut suspends = false;

                effect.kind().for_each_retained_block(|_| suspends = true);

                if suspends && !stores.is_empty() {
                    suspended = Some((*operation, effect));
                } else {
                    operations.push(*operation);
                }
            }

            let before_suspension = stores.len();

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

            if let Some((operation, effect)) = suspended {
                assert!(
                    !hands_off && stores.len() == before_suspension,
                    "{block:?} of {:?} changes no drop flag after {operation:?}, which can suspend",
                    self.unit.key()
                );

                // A block lists its operations in the unit's order, so the cleanup moves behind the new stores.
                let moved = builder.push_operation(block, effect.source().clone(), effect.kind().clone(), None)?;

                builder.remove_operation(operation);
                operations.push(moved.operation());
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
