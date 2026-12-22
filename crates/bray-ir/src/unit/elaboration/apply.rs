use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::{
    MirBlockId, MirOperationId, MirPlace, MirPlaceEffect, MirProjection, MirScopeEnd, MirSourceAnchor, MirStorage,
    MirStorageId, MirStorageKind, MirTerminatorKind, MirUnit, MirUnitBuilder, named_place,
};
use bray_mir_construction::MirConstructionCapability;

use super::super::MirCapacityError;
use super::flags::{FlagMatch, FlagStore, flag_type, match_flag};
use super::plan::{MirCleanupPlan, MirCleanupScalars};

/// Adds the operations that reach the target of the owned indirection in a place to the end of a block, and returns the
/// target's place.
pub type ReachOwnedTarget<'context> = &'context dyn Fn(
    &mut MirUnitBuilder,
    MirBlockId,
    &MirSourceAnchor,
    &MirPlace,
) -> Result<MirPlace, MirCapacityError>;

/// Adds the calls that the end of the value in a place makes to the end of a block, and returns the block that follows
/// them. The flag says whether the value's own finalizer runs.
pub type MakeEndCalls<'context> = &'context dyn Fn(
    &mut MirUnitBuilder,
    MirBlockId,
    &MirSourceAnchor,
    &MirPlace,
    bool,
) -> Result<MirBlockId, MirCapacityError>;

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
/// array, and follows every effect on its place or a place around it. An effect behind a pointer that lowering made to
/// reach a place is an effect on that place. The elaborated body no longer states which places its
/// pointers address, so later passes may forward or drop an owner freely.
///
/// What is left of an owned indirection's target ends through a pointer that `reach_target` makes.
///
/// With `end_calls`, the result is a body for proofs about what the ends run. Each end comes after the calls that it
/// makes, and the body still states which places its pointers address and where its scopes end.
///
/// # Errors
///
/// Returns an error when a new block, storage, value or operation does not fit its identity space.
pub fn elaborate_cleanup(
    capability: MirConstructionCapability,
    unit: &MirUnit,
    plan: &MirCleanupPlan,
    scalars: &MirCleanupScalars,
    reach_target: ReachOwnedTarget<'_>,
    end_calls: Option<MakeEndCalls<'_>>,
) -> Result<MirUnit, MirCapacityError> {
    let mut builder = MirUnitBuilder::for_expansion(capability, unit);

    if end_calls.is_none() {
        builder.forget_addresses();
    }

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

    let elaboration = Elaboration {
        unit,
        plan,
        scalars,
        reach_target,
        end_calls,
        flags: &flags,
    };

    elaboration.place_flags(&mut builder, &candidates)?;

    let mut ended = BTreeMap::new();

    for exit in plan.exits() {
        ended.extend(elaboration.exit(&mut builder, exit)?);
    }

    if end_calls.is_some() {
        builder.set_scope_ends(elaboration.scope_ends(&builder, &ended));
    }

    let elaborated = builder.finish(unit.entry());

    if let Err(error) = elaborated.validate() {
        panic!("cleanup elaboration must produce a valid unit for {:?}: {error}", unit.key());
    }

    if plan.flags().is_empty() {
        return Ok(elaborated);
    }

    // The flag stores stand between the body's own effects, so the operations are numbered again.
    let (numbered, _) = super::super::reconstruct_reachable(capability, &elaborated)?;

    Ok(numbered)
}

/// A point between the operations of a block: the block and how many of its operations come before.
pub(super) type BlockPoint = (MirBlockId, usize);

/// The cleanup elaboration of one body.
pub(super) struct Elaboration<'plan> {
    pub(super) unit: &'plan MirUnit,
    pub(super) plan: &'plan MirCleanupPlan,
    pub(super) scalars: &'plan MirCleanupScalars,
    pub(super) reach_target: ReachOwnedTarget<'plan>,
    pub(super) end_calls: Option<MakeEndCalls<'plan>>,
    /// The storage of each drop flag of the plan.
    pub(super) flags: &'plan [MirStorageId],
}

/// One place effect, as an operation, terminator or edge visits it.
type Effect = (MirStorageId, Vec<MirProjection>, MirPlaceEffect);

impl Elaboration<'_> {
    /// Returns the place that drop flags know a place of the checked body by.
    pub(super) fn named(&self, place: &MirPlace) -> MirPlace {
        let (storage, projections) = self.named_projections(place.storage(), place.projections());

        MirPlace::new(storage, projections.iter().cloned(), place.ty())
    }

    fn named_projections<'place>(
        &'place self,
        storage: MirStorageId,
        projections: &'place [MirProjection],
    ) -> (MirStorageId, Cow<'place, [MirProjection]>) {
        named_place(
            |storage| self.unit.storage(storage).and_then(MirStorage::addresses),
            storage,
            projections,
        )
    }

    /// Adds the stores that keep each drop flag up to date.
    ///
    /// An effect that takes a value out of a place clears its flag first, so the broadcast of a frame that suspends in
    /// the effect finds the flag clear. An effect that puts a value into a place sets its flag afterwards. Nothing may
    /// stand between a call and the check of its outcome, so a flag that the call sets is set where each successor starts.
    /// An effect of one edge also happens where that edge arrives, unless the block has no other successor. The entry
    /// block first sets each flag: set for a parameter's value, clear otherwise.
    fn place_flags(
        &self,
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

        let mut arrivals = BTreeMap::from([(entry, initial)]);
        let mut blocks = Vec::new();

        for (block, data) in self.unit.blocks_with_ids() {
            let terminator = data.terminator();
            let checked = matches!(terminator.kind(), MirTerminatorKind::CheckCallOutcome { .. });

            let (effects, exit): (Vec<MirOperationId>, Vec<MirOperationId>) = data
                .operations()
                .iter()
                .copied()
                .partition(|operation| !candidates.contains(operation));

            let mut operations = Vec::new();
            let mut pending = Vec::new();

            for operation in effects {
                let effect = self.unit.operation(operation).expect("a block lists operations of its body");
                let source = effect.source();
                let effects = collect(|visit| effect.kind().for_each_place_effect(visit));

                self.push(builder, block, std::mem::take(&mut pending), &mut operations)?;
                self.push(builder, block, self.stores(source, &effects, false), &mut operations)?;
                operations.push(operation);

                pending = self.stores(source, &effects, true);
            }

            let effects = collect(|visit| terminator.kind().for_each_place_effect(visit));

            for set in [false, true] {
                pending.extend(self.stores(terminator.source(), &effects, set));
            }

            let mut edges = Vec::new();

            terminator.kind().for_each_successor_edge(|successor| {
                let effects = collect(|visit| successor.for_each_place_effect(visit));

                let stores = [false, true]
                    .into_iter()
                    .flat_map(|set| self.stores(terminator.source(), &effects, set));

                edges.push((successor.target(), stores.collect::<Vec<_>>()));
            });

            if checked {
                for (_, edge) in &mut edges {
                    edge.splice(0..0, pending.iter().cloned());
                }

                pending.clear();
            }

            match edges.as_mut_slice() {
                [(_, edge)] => pending.append(edge),
                edges => {
                    for (target, edge) in edges.iter_mut().filter(|(_, edge)| !edge.is_empty()) {
                        assert_eq!(
                            predecessors(self.unit, *target),
                            1,
                            "drop flag stores entering {target:?} in {:?} need a block with one predecessor",
                            self.unit.key()
                        );

                        arrivals.insert(*target, std::mem::take(edge));
                    }
                }
            }

            self.push(builder, block, pending, &mut operations)?;

            // The exit's candidates end the block's effects.
            operations.extend(exit);
            blocks.push((block, operations));
        }

        for (block, operations) in blocks {
            let mut all = Vec::new();

            self.push(builder, block, arrivals.remove(&block).unwrap_or_default(), &mut all)?;
            all.extend(operations);
            builder.set_block_operations(block, all);
        }

        Ok(())
    }

    /// Returns where the scopes of the body end in the elaborated one. `ended` says where each cleanup candidate is done.
    fn scope_ends(&self, builder: &MirUnitBuilder, ended: &BTreeMap<MirOperationId, BlockPoint>) -> Vec<MirScopeEnd> {
        self.unit
            .blocks_with_ids()
            .flat_map(|(block, data)| {
                self.unit.scope_ends(block).iter().map(move |end| {
                    let (block, position) = match end.position().checked_sub(1).map(|last| data.operations()[last]) {
                        Some(last) => ended.get(&last).copied().unwrap_or_else(|| {
                            let kept = builder.block_operations(block).iter().position(|kept| *kept == last);

                            (block, kept.expect("only cleanup candidates leave their block") + 1)
                        }),
                        None => (block, 0),
                    };

                    MirScopeEnd::new(block, position, end.storages().into())
                })
            })
            .collect()
    }

    fn push(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        stores: Vec<FlagStore>,
        operations: &mut Vec<MirOperationId>,
    ) -> Result<(), MirCapacityError> {
        for store in stores {
            operations.extend(store.push(builder, block, self.scalars.flag)?);
        }

        Ok(())
    }

    /// Returns the flag stores of the effects that put a value into a place, or of those that take one out.
    fn stores(&self, source: &MirSourceAnchor, effects: &[Effect], set: bool) -> Vec<FlagStore> {
        let mut stores = Vec::new();

        for (storage, projections, effect) in effects {
            let matches = match effect {
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign => set,
                MirPlaceEffect::Move | MirPlaceEffect::End => !set,
                MirPlaceEffect::Read
                | MirPlaceEffect::Measure
                | MirPlaceEffect::Borrow(_)
                | MirPlaceEffect::Update => false,
            };

            if !matches {
                continue;
            }

            let (storage, projections) = self.named_projections(*storage, projections);

            for (flag, flag_storage) in self.plan.flags().iter().zip(self.flags) {
                if let Some(FlagMatch::Covers { entries, below }) =
                    match_flag(flag, *flag_storage, self.scalars.flag, (storage, &projections))
                {
                    stores.push(FlagStore {
                        source: source.clone(),
                        entries,
                        below,
                        set,
                        initialize: false,
                    });
                }
            }
        }

        stores
    }
}

/// Collects the place effects that `visit` reports.
fn collect(visit: impl FnOnce(&mut dyn FnMut(MirStorageId, &[MirProjection], MirPlaceEffect))) -> Vec<Effect> {
    let mut effects = Vec::new();

    visit(&mut |storage, projections, effect| effects.push((storage, projections.to_vec(), effect)));

    effects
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
