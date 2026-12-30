use std::collections::{BTreeMap, BTreeSet};

use bray_mir_construction::MirConstructionCapability;

use crate::{
    MirBlock, MirBlockId, MirCapacityError, MirCleanupExit, MirFrameDescriptor, MirOperand, MirOperation,
    MirOperationId, MirRequiredProof, MirScopeEnd, MirStorageId, MirTerminatorKind, MirUnit, MirUnitBuilder,
    MirValueId,
};

use super::local_id_remap::{MirLocalIdMapping, remap_operand_ids, remap_operation, remap_terminator};
use crate::walk::{for_each_operation_storage, for_each_terminator_storage, visit_place_operands};

/// Explicit old-to-new identities produced by immutable MIR reconstruction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MirReconstructionMappings {
    unit: crate::MirUnitId,
    blocks: Vec<Option<MirBlockId>>,
    operations: Vec<Option<MirOperationId>>,
    storages: Vec<Option<MirStorageId>>,
    values: Vec<Option<MirValueId>>,
    aliases: Aliases,
}

/// What stands in for each value and each whole storage that does not survive, in the identities of the old unit.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Aliases {
    pub(super) values: BTreeMap<MirValueId, MirOperand>,
    pub(super) storages: BTreeMap<MirStorageId, MirOperand>,
}

impl Aliases {
    fn get(&self, operand: &MirOperand) -> Option<&MirOperand> {
        match operand {
            MirOperand::Value(value) => self.values.get(value),
            MirOperand::Copy(place) | MirOperand::Move(place) if place.projections().is_empty() => {
                self.storages.get(&place.storage())
            }
            _ => None,
        }
    }
}

impl MirReconstructionMappings {
    /// Returns the rebuilt identity of a surviving block.
    pub fn block(&self, old: MirBlockId) -> Option<MirBlockId> {
        self.local_mapping(old.unit(), old.to_index(), &self.blocks)
    }

    /// Returns the rebuilt identity of a surviving operation.
    pub fn operation(&self, old: MirOperationId) -> Option<MirOperationId> {
        self.local_mapping(old.unit(), old.to_index(), &self.operations)
    }

    /// Returns the rebuilt identity of a surviving storage allocation.
    pub fn storage(&self, old: MirStorageId) -> Option<MirStorageId> {
        self.local_mapping(old.unit(), old.to_index(), &self.storages)
    }

    /// Returns the rebuilt identity of a surviving value.
    pub fn value(&self, old: MirValueId) -> Option<MirValueId> {
        self.local_mapping(old.unit(), old.to_index(), &self.values)
    }

    fn local_mapping<T: Copy>(
        &self,
        unit: crate::MirUnitId,
        index: Option<usize>,
        mappings: &[Option<T>],
    ) -> Option<T> {
        if unit != self.unit {
            return None;
        }

        mappings.get(index?).copied().flatten()
    }
}

impl MirLocalIdMapping for MirReconstructionMappings {
    fn block(&self, old: MirBlockId) -> MirBlockId {
        MirReconstructionMappings::block(self, old).expect("surviving MIR must not reference a removed block")
    }

    fn storage(&self, old: MirStorageId) -> MirStorageId {
        MirReconstructionMappings::storage(self, old).expect("surviving MIR must not reference removed storage")
    }

    fn value(&self, old: MirValueId) -> MirValueId {
        MirReconstructionMappings::value(self, old).expect("surviving MIR must not reference a removed value")
    }

    fn remap_operand(&self, operand: &mut MirOperand) {
        while let Some(alias) = self.aliases.get(operand) {
            // Each use owns its operand.
            *operand = alias.clone();
        }

        remap_operand_ids(operand, self);
    }
}

/// A unit with other terminators for some blocks, without some operations and with one block in place of equal ones.
#[derive(Clone, Copy)]
pub(super) struct Edits<'edit> {
    pub(super) unit: &'edit MirUnit,
    pub(super) terminators: &'edit BTreeMap<MirBlockId, MirTerminatorKind>,
    pub(super) omitted: &'edit BTreeSet<MirOperationId>,
    /// The block that stands in for each block with an equal one. It stands for itself.
    pub(super) shared: &'edit BTreeMap<MirBlockId, MirBlockId>,
}

impl<'edit> Edits<'edit> {
    pub(super) const fn none(unit: &'edit MirUnit) -> Self {
        Self {
            unit,
            terminators: const { &BTreeMap::new() },
            omitted: const { &BTreeSet::new() },
            shared: const { &BTreeMap::new() },
        }
    }

    pub(super) const fn new(
        unit: &'edit MirUnit,
        terminators: &'edit BTreeMap<MirBlockId, MirTerminatorKind>,
        omitted: &'edit BTreeSet<MirOperationId>,
    ) -> Self {
        Self { terminators, omitted, ..Self::none(unit) }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.terminators.is_empty() && self.omitted.is_empty() && self.shared.is_empty()
    }

    /// Returns the block that runs where the unit names `block`.
    fn shared_block(&self, block: MirBlockId) -> MirBlockId {
        self.shared.get(&block).copied().unwrap_or(block)
    }

    pub(super) fn block(&self, block: MirBlockId) -> &'edit MirBlock {
        self.unit.block(block).expect("a reachable MIR block must resolve")
    }

    pub(super) fn terminator(&self, block: MirBlockId) -> &'edit MirTerminatorKind {
        self.terminators
            .get(&block)
            .unwrap_or_else(|| self.block(block).terminator().kind())
    }

    /// Returns the operations that a block keeps, in their order.
    pub(super) fn operations(
        &self,
        block: MirBlockId,
    ) -> impl DoubleEndedIterator<Item = (MirOperationId, &'edit MirOperation)> {
        let Self { unit, omitted, .. } = *self;

        self.block(block)
            .operations()
            .iter()
            .filter(|operation| !omitted.contains(operation))
            .map(|operation| {
                (
                    *operation,
                    unit.operation(*operation).expect("a surviving MIR operation must resolve"),
                )
            })
    }
}

/// Rebuilds one unit from its entry and externally resumable frame entries.
///
/// Reconstruction preserves every operation in a surviving block. It does not decide whether an
/// operation is pure or whether an ownership or cleanup effect can be removed. The rebuilt unit numbers its operations and
/// values block by block, in the order each block lists them.
pub fn reconstruct_reachable(
    capability: MirConstructionCapability,
    unit: &MirUnit,
) -> Result<(MirUnit, MirReconstructionMappings), MirCapacityError> {
    reconstruct_with_edits(capability, unit, &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new())
}

/// Rebuilds a unit after replacing terminators and omitting proven dead operations.
///
/// Callers must preserve effects and ensure no surviving operand refers to an omitted result.
/// Replacement terminators must refer to existing blocks and satisfy their checked contracts.
/// Value aliases must point to earlier dominating definitions that remain semantically equal.
pub fn reconstruct_with_edits(
    _capability: MirConstructionCapability,
    unit: &MirUnit,
    terminators: &BTreeMap<MirBlockId, MirTerminatorKind>,
    omitted_operations: &BTreeSet<MirOperationId>,
    value_aliases: &BTreeMap<MirValueId, MirValueId>,
) -> Result<(MirUnit, MirReconstructionMappings), MirCapacityError> {
    let edits = Edits::new(unit, terminators, omitted_operations);

    let aliases = Aliases {
        values: value_aliases
            .iter()
            .map(|(value, source)| (*value, MirOperand::Value(*source)))
            .collect(),
        ..Aliases::default()
    };

    reconstruct(edits, &single_blocks(edits), aliases, &BTreeMap::new())
}

/// Rebuilds a unit whose descriptor no longer lists every state that the unit names. Only blocks that nothing enters
/// anymore can name such a state.
pub(super) fn reconstruct_without_entries(
    _capability: MirConstructionCapability,
    unit: &MirUnit,
    terminators: &BTreeMap<MirBlockId, MirTerminatorKind>,
    omitted_operations: &BTreeSet<MirOperationId>,
) -> Result<MirUnit, MirCapacityError> {
    let edits = Edits::new(unit, terminators, omitted_operations);

    let (unit, _) = reconstruct(edits, &single_blocks(edits), Aliases::default(), &BTreeMap::new())?;

    Ok(unit)
}

/// Rebuilds a unit without some moves and with one storage for all slots that `joined` maps to it.
///
/// Callers must ensure that joined slots have one type and never hold values at the same time.
pub(super) fn reconstruct_with_slots(
    _capability: MirConstructionCapability,
    unit: &MirUnit,
    omitted_operations: &BTreeSet<MirOperationId>,
    joined: &BTreeMap<MirStorageId, MirStorageId>,
) -> Result<MirUnit, MirCapacityError> {
    let edits = Edits { omitted: omitted_operations, ..Edits::none(unit) };

    let (unit, _) = reconstruct(edits, &single_blocks(edits), Aliases::default(), joined)?;

    Ok(unit)
}

/// Rebuilds a unit in which the block that `shared` names stands in for each block with an equal one.
///
/// Callers must ensure that the blocks do the same wherever the unit names them.
pub(super) fn reconstruct_with_shared_blocks(
    _capability: MirConstructionCapability,
    unit: &MirUnit,
    shared: &BTreeMap<MirBlockId, MirBlockId>,
) -> Result<MirUnit, MirCapacityError> {
    let edits = Edits { shared, ..Edits::none(unit) };

    let (unit, _) = reconstruct(edits, &single_blocks(edits), Aliases::default(), &BTreeMap::new())?;

    Ok(unit)
}

/// Returns each block that control still reaches as a run of its own.
fn single_blocks(edits: Edits<'_>) -> Vec<Vec<MirBlockId>> {
    retained_blocks(edits).into_iter().map(|block| vec![block]).collect()
}

/// Rebuilds a unit with one block for each run of `runs`.
///
/// Each block of a run except the last one only continues at the next one, which nothing else enters. `aliases` holds
/// what each parameter inside a run receives, and what each storage that the edits no longer fill passes on.
pub(super) fn reconstruct(
    edits: Edits<'_>,
    runs: &[Vec<MirBlockId>],
    aliases: Aliases,
    joined: &BTreeMap<MirStorageId, MirStorageId>,
) -> Result<(MirUnit, MirReconstructionMappings), MirCapacityError> {
    let unit = edits.unit;
    let mut storages = retained_storages(edits, runs);

    let slot =
        |storage: MirStorageId| local_index(unit, storage.unit(), storage.to_index(), unit.storages().len(), "storage");

    for (storage, shared) in joined {
        let retained = std::mem::replace(&mut storages[slot(*storage)], false);

        storages[slot(*shared)] |= retained;
    }

    let mut mappings = build_mappings(edits, runs, &storages, aliases);

    for (storage, shared) in joined {
        mappings.storages[slot(*storage)] = mappings.storages[slot(*shared)];
    }

    let mut reconstructed = rebuild_unit(edits, runs, |storage| storages[slot(storage)], &mappings)?;

    keep_marks(&mut reconstructed, edits, runs, &mappings);

    if let Err(error) = reconstructed.validate() {
        panic!("MIR reconstruction must produce a valid unit for {:?}: {error}", unit.key());
    }

    Ok((reconstructed, mappings))
}

/// Marks what the flow checker reads about a body in its reconstruction.
fn keep_marks(
    reconstructed: &mut MirUnit,
    edits: Edits<'_>,
    runs: &[Vec<MirBlockId>],
    mappings: &MirReconstructionMappings,
) {
    let Edits { unit, terminators, .. } = edits;

    // The order of the new identities can differ from the old one.
    let exit = |exit| match exit {
        MirCleanupExit::Returning(storage) => MirCleanupExit::Returning(
            mappings
                .storage(storage)
                .expect("a reconstruction keeps the storage of a returned value"),
        ),
        exit => exit,
    };

    let candidates = unit
        .cleanup_candidates()
        .iter()
        .filter_map(|id| Some((mappings.operation(*id)?, exit(unit.cleanup_exit(*id)))))
        .collect::<BTreeMap<_, _>>();

    let checks = |blocks: &[MirBlockId]| {
        let kept = blocks.iter().filter(|block| !terminators.contains_key(block));

        kept.filter_map(|block| mappings.block(*block))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };

    let proof = |proof: &MirRequiredProof| match proof {
        MirRequiredProof::SourceFillsArray { cursor, source, array } => MirRequiredProof::SourceFillsArray {
            cursor: mappings
                .storage(*cursor)
                .expect("a reconstruction keeps the storage of an iterated cursor"),
            source: *source,
            array: *array,
        },
        MirRequiredProof::OneYield { yields, array } => MirRequiredProof::OneYield {
            yields: mappings
                .storage(*yields)
                .expect("a reconstruction keeps the storage that counts the yields of an iteration"),
            array: *array,
        },
        proof @ (MirRequiredProof::NoElseBody | MirRequiredProof::NoResult | MirRequiredProof::NoBreak { .. }) => {
            proof.clone()
        }
    };

    let required_proofs = unit
        .required_proofs()
        .iter()
        .filter(|(block, proof)| {
            // A block that ends in another way no longer stands in for what source leaves out.
            !matches!(proof, MirRequiredProof::NoElseBody | MirRequiredProof::NoResult)
                || !terminators.contains_key(block)
        })
        .filter_map(|(block, required)| Some((mappings.block(*block)?, proof(required))))
        .collect::<BTreeMap<_, _>>();

    let scope_end = |end: &MirScopeEnd| {
        // The block that stands in for this one states its own ends.
        if edits.shared.contains_key(&end.block()) {
            return None;
        }

        let block = mappings.block(end.block())?;
        let run = &runs[block.to_index()?];
        let earlier = run.iter().take_while(|block| **block != end.block());

        let before = unit.block(end.block())?.operations()[..end.position()]
            .iter()
            .filter(|id| mappings.operation(**id).is_some());

        let position = earlier.flat_map(|block| edits.operations(*block)).count() + before.count();
        let storages = end.storages().iter().filter_map(|storage| mappings.storage(*storage));

        Some(MirScopeEnd::new(block, position, storages.collect()))
    };

    reconstructed.cleanup_candidates = candidates.keys().copied().collect();
    reconstructed.cleanup_exits = candidates.into_values().collect();
    reconstructed.asserted_checks = checks(unit.asserted_checks());
    reconstructed.entry_checks = checks(unit.entry_checks());
    reconstructed.required_proofs = required_proofs.into_iter().collect();
    reconstructed.scope_ends = unit.scope_ends.iter().filter_map(scope_end).collect();
}

/// Returns the blocks of a unit that control can reach from its entry or where code outside the unit resumes it.
pub(super) fn retained_blocks(edits: Edits<'_>) -> Vec<MirBlockId> {
    let unit = edits.unit;
    let mut pending = vec![unit.entry()];

    if let Some(descriptor) = unit.frame_descriptor() {
        pending.extend(
            descriptor
                .states()
                .iter()
                .flat_map(|state| [state.entry(), state.retention().broadcast()]),
        );
    }

    if let Some(continuation) = unit.cleanup_continuation() {
        pending.push(continuation.tail());
    }

    reachable_with_edits(edits, pending, &BTreeMap::new())
}

/// Returns the closed MIR blocks reachable from explicit entries and established handoff edges.
/// Additional edges belong to the same unit and do not change operation effects.
pub fn reachable_blocks(
    unit: &MirUnit,
    entries: impl IntoIterator<Item = MirBlockId>,
    handoffs: &BTreeMap<MirBlockId, Vec<MirBlockId>>,
) -> BTreeSet<MirBlockId> {
    reachable_with_edits(Edits::none(unit), entries.into_iter().collect(), handoffs)
        .into_iter()
        .collect()
}

/// Returns the blocks reachable from `pending` in the order of the unit.
fn reachable_with_edits(
    edits: Edits<'_>,
    mut pending: Vec<MirBlockId>,
    handoffs: &BTreeMap<MirBlockId, Vec<MirBlockId>>,
) -> Vec<MirBlockId> {
    let unit = edits.unit;
    let mut retained = vec![false; unit.blocks().len()];

    while let Some(block) = pending.pop() {
        let block = edits.shared_block(block);
        let index = local_index(unit, block.unit(), block.to_index(), retained.len(), "block");

        if retained[index] {
            continue;
        }

        retained[index] = true;

        if let Some(successors) = handoffs.get(&block) {
            pending.extend(successors);
        }

        for (_, operation) in edits.operations(block) {
            operation.kind().for_each_retained_block(|entry| pending.push(entry));
        }

        edits.terminator(block).for_each_successor(|successor| pending.push(successor));
    }

    unit.blocks_with_ids()
        .zip(retained)
        .filter(|(_, retained)| *retained)
        .map(|((block, _), _)| block)
        .collect()
}

fn retained_storages(edits: Edits<'_>, runs: &[Vec<MirBlockId>]) -> Vec<bool> {
    let unit = edits.unit;
    let mut retained = vec![false; unit.storages().len()];
    let mut retain = |storage| retain_storage(unit, &mut retained, storage);

    for block in runs.iter().flatten() {
        for (_, operation) in edits.operations(*block) {
            for_each_operation_storage(operation.kind(), &mut retain);
        }

        for_each_terminator_storage(edits.terminator(*block), &mut retain);
    }

    // A frame that owns its completed result keeps that result's slot.
    if unit.frame_descriptor().is_some_and(|frame| frame.completion_state().is_some()) {
        for (storage, data) in unit.storages_with_ids() {
            if matches!(data.kind(), crate::MirStorageKind::FrameCompletion) {
                retain_storage(unit, &mut retained, storage);
            }
        }
    }

    if let Some(continuation) = unit.cleanup_continuation() {
        retain_storage(unit, &mut retained, continuation.receiver());

        if let Some(record) = continuation.record() {
            retain_storage(unit, &mut retained, record);
        }
    }

    retained
}

fn retain_storage(unit: &MirUnit, retained: &mut [bool], storage: MirStorageId) {
    let index = local_index(unit, storage.unit(), storage.to_index(), retained.len(), "storage");

    if std::mem::replace(&mut retained[index], true) {
        return;
    }

    // A pointer names the place that it addresses, also when nothing else in the unit does.
    if let Some(addressed) = unit.storages()[index].addresses() {
        retain_storage(unit, retained, addressed.storage());

        visit_place_operands(addressed, &mut |operand| {
            if let MirOperand::Copy(place) | MirOperand::Move(place) = operand {
                retain_storage(unit, retained, place.storage());
            }
        });
    }
}

fn build_mappings(
    edits: Edits<'_>,
    runs: &[Vec<MirBlockId>],
    storages: &[bool],
    aliases: Aliases,
) -> MirReconstructionMappings {
    let unit = edits.unit;
    let mut blocks = vec![None; unit.blocks().len()];
    let mut operations = Numbering::new(unit.operations().len());
    let mut values = Numbering::new(unit.values().len());

    let value_index =
        |value: MirValueId| local_index(unit, value.unit(), value.to_index(), unit.values().len(), "value");

    for (slot, run) in runs.iter().enumerate() {
        let slot = u32::try_from(slot).expect("a rebuilt unit has no more blocks than before");

        for parameter in edits.block(run[0]).parameters() {
            values.push(value_index(*parameter));
        }

        for block in run {
            let index = local_index(unit, block.unit(), block.to_index(), blocks.len(), "block");

            blocks[index] = Some(MirBlockId::from_slot(unit.unit(), slot));

            for (id, operation) in edits.operations(*block) {
                operations.push(local_index(
                    unit,
                    id.unit(),
                    id.to_index(),
                    unit.operations().len(),
                    "operation",
                ));

                if let Some(result) = operation.result() {
                    values.push(value_index(result));
                }
            }
        }
    }

    let block_index = |block: MirBlockId| local_index(unit, block.unit(), block.to_index(), blocks.len(), "block");

    let shared = edits
        .shared
        .iter()
        .map(|(block, shared)| (block_index(*block), block_index(*shared)))
        .collect::<Vec<_>>();

    for (block, shared) in shared {
        blocks[block] = blocks[shared];
    }

    MirReconstructionMappings {
        unit: unit.unit(),
        blocks,
        operations: operations.finish(|slot| MirOperationId::from_slot(unit.unit(), slot)),
        storages: compact_mapping(storages, |slot| MirStorageId::from_slot(unit.unit(), slot)),
        values: values.finish(|slot| MirValueId::from_slot(unit.unit(), slot)),
        aliases,
    }
}

/// The new slots of a local table's surviving nodes, in the order they are numbered.
struct Numbering {
    slots: Vec<Option<u32>>,
    next: u32,
}

impl Numbering {
    fn new(length: usize) -> Self {
        Self { slots: vec![None; length], next: 0 }
    }

    fn push(&mut self, old: usize) {
        let previous = self.slots[old].replace(self.next);

        assert!(previous.is_none(), "a MIR node belongs to exactly one block");

        self.next = self
            .next
            .checked_add(1)
            .expect("validated MIR table size must fit local identities");
    }

    fn finish<T>(self, from_slot: impl Fn(u32) -> T) -> Vec<Option<T>> {
        self.slots.into_iter().map(|slot| slot.map(&from_slot)).collect()
    }
}

fn compact_mapping<T>(retained: &[bool], from_slot: impl Fn(u32) -> T) -> Vec<Option<T>> {
    let mut numbering = Numbering::new(retained.len());

    for (old, _) in retained.iter().enumerate().filter(|(_, retained)| **retained) {
        numbering.push(old);
    }

    numbering.finish(from_slot)
}

/// Rebuilds a unit with one block for each run of `runs`.
///
/// `mappings` names every surviving node by the identity it receives: blocks in the order of the runs, and operations
/// and values run by run in the order the blocks list them.
fn rebuild_unit(
    edits: Edits<'_>,
    runs: &[Vec<MirBlockId>],
    storages: impl Fn(MirStorageId) -> bool,
    mappings: &impl MirLocalIdMapping,
) -> Result<MirUnit, MirCapacityError> {
    let unit = edits.unit;
    let mut builder = MirUnitBuilder::for_reconstruction(unit);

    // Every rebuilt node owns its source anchor independently of the input snapshot.
    for run in runs {
        let first = edits.block(run[0]);
        let actual = builder.push_block(first.source().clone(), first.kind())?;

        assert_eq!(actual, mappings.block(run[0]), "MIR block reconstruction order changed");
    }

    for (old, storage) in unit.storages_with_ids().filter(|(old, _)| storages(*old)) {
        let actual = match storage.addresses() {
            Some(addressed) => {
                let mut addressed = addressed.clone();

                addressed.remap_local_ids(mappings);

                builder.push_address_storage(storage.source().clone(), storage.ty(), addressed)?
            }
            None => builder.push_storage(storage.source().clone(), storage.kind().clone(), storage.ty())?,
        };

        assert_eq!(actual, mappings.storage(old), "MIR storage reconstruction order changed");
    }

    for run in runs {
        let mapped = mappings.block(run[0]);

        for parameter in edits.block(run[0]).parameters() {
            let value = unit.value(*parameter).expect("a surviving MIR block parameter must resolve");
            let actual = builder.push_block_parameter(mapped, value.source().clone(), value.ty())?;

            assert_eq!(actual, mappings.value(*parameter), "MIR value reconstruction order changed");
        }

        for (_, data) in run.iter().flat_map(|block| edits.operations(*block)) {
            let mut kind = data.kind().clone();

            remap_operation(&mut kind, mappings);

            let result = data
                .result()
                .map(|result| unit.value(result).expect("a surviving MIR operation result must resolve").ty());

            let commit = builder.push_operation(mapped, data.source().clone(), kind, result)?;

            assert_eq!(
                commit.result(),
                data.result().map(|result| mappings.value(result)),
                "MIR operation result reconstruction order changed"
            );
        }

        let last = *run.last().expect("a run holds at least one block");
        let mut kind = edits.terminator(last).clone();

        remap_terminator(&mut kind, mappings);

        builder.set_terminator(mapped, edits.block(last).terminator().source().clone(), kind);
    }

    if let Some(descriptor) = unit.frame_descriptor() {
        // The output descriptor owns its state table independently of the input snapshot.
        let mut descriptor: MirFrameDescriptor = descriptor.clone();

        descriptor.remap_local_ids(mappings);
        builder.set_frame_descriptor(descriptor);
    }

    if let Some(continuation) = unit.cleanup_continuation() {
        let mut continuation = *continuation;

        continuation.remap_local_ids(mappings);
        builder.set_cleanup_continuation(Some(continuation));
    }

    Ok(builder.finish(mappings.block(unit.entry())))
}

fn local_index(unit: &MirUnit, owner: crate::MirUnitId, index: Option<usize>, length: usize, kind: &str) -> usize {
    assert_eq!(owner, unit.unit(), "MIR {kind} belongs to another unit");

    let index = index.unwrap_or_else(|| panic!("MIR {kind} has no valid slot"));

    assert!(index < length, "MIR {kind} was not allocated");

    index
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use bray_bound_tree::{
        InlineAssemblyContract, InlineAssemblyOperand, InlineAssemblyOperandKind, MAX_INLINE_ASSEMBLY_OPERANDS,
    };
    use bray_runtime_interface::{ProtectedAsyncFrameId, ProtectedFrameAbiVersions, RuntimeAbiRole, RuntimeAbiVersion};
    use bray_testing::test_bound_unit;

    use super::{reconstruct_reachable, reconstruct_with_edits};
    use crate::{
        MirAsyncOperation, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge, MirFrameDescriptor, MirFrameState,
        MirFrameStateId, MirImmediateValue, MirInlineAssemblyTerminator, MirOperand, MirOperationKind, MirPlace,
        MirRuntimeReference, MirStorageKind, MirStoreKind, MirSuspensionKind, MirTerminatorKind, MirUnaryOperator,
        MirUnit, MirUnitBuilder, MirUnitKind,
    };

    #[test]
    fn unchanged_reconstruction_preserves_loops_joins_and_source_mapping() {
        let (unit, _) = ordinary_unit(false);

        let (reconstructed, mappings) =
            reconstruct_reachable(bray_mir_construction::MirConstructionCapability::obtain(), &unit)
                .unwrap_or_else(|error| panic!("test MIR must reconstruct: {error:?}"));

        assert_eq!(reconstructed, unit);

        for (block, _) in unit.blocks_with_ids() {
            assert_eq!(mappings.block(block), Some(block));
        }

        for (operation, _) in unit.operations_with_ids() {
            assert_eq!(mappings.operation(operation), Some(operation));
        }

        for (storage, _) in unit.storages_with_ids() {
            assert_eq!(mappings.storage(storage), Some(storage));
        }
    }

    #[test]
    fn reconstruction_keeps_the_storage_that_only_a_pointer_names() {
        let bound = test_bound_unit(43);
        let source = crate::MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            crate::test_support::test_target(),
        );

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let mut storage = || {
            builder
                .push_storage(source.clone(), MirStorageKind::Temporary, ty)
                .expect("the unit has room for a storage")
        };

        let unused = storage();
        let owner = storage();
        let addressed = MirPlace::new(owner, [], ty);

        let pointer = builder
            .push_address_storage(source.clone(), ty, addressed)
            .expect("the unit has room for a storage");

        push_store(&mut builder, entry, source.clone(), pointer, ty);
        builder.set_terminator(entry, source, MirTerminatorKind::Return { value: None });

        let unit = builder.finish(entry);

        let (reconstructed, mappings) =
            reconstruct_reachable(bray_mir_construction::MirConstructionCapability::obtain(), &unit)
                .expect("the unit has room for its reconstruction");

        let owner = mappings.storage(owner).expect("the pointer needs its owner");
        let pointer = mappings.storage(pointer).expect("the unit uses the pointer");

        assert_eq!(mappings.storage(unused), None);

        assert_eq!(
            reconstructed.storage(pointer).and_then(crate::MirStorage::addresses),
            Some(&MirPlace::new(owner, [], ty))
        );
    }

    #[test]
    fn reconstruction_removes_unreachable_blocks_and_compacts_local_tables() {
        let (unit, dead) = ordinary_unit(true);

        let dead = dead.expect("test unit must contain an unreachable branch");

        let old_live_storage = unit
            .storages_with_ids()
            .nth(1)
            .expect("test unit must contain live storage after dead storage")
            .0;

        let old_live_operation = unit
            .operations_with_ids()
            .nth(1)
            .expect("test unit must contain a live operation after a dead operation")
            .0;

        let (reconstructed, mappings) =
            reconstruct_reachable(bray_mir_construction::MirConstructionCapability::obtain(), &unit)
                .unwrap_or_else(|error| panic!("test MIR must reconstruct: {error:?}"));

        assert_eq!(reconstructed.validate(), Ok(()));
        assert_eq!(reconstructed.blocks().len(), unit.blocks().len() - 1);
        assert_eq!(reconstructed.operations().len(), 1);
        assert_eq!(reconstructed.storages().len(), 1);
        assert_eq!(mappings.block(dead), None);

        assert_eq!(
            mappings.storage(old_live_storage),
            reconstructed.storages_with_ids().next().map(|pair| pair.0)
        );

        assert_eq!(
            mappings.operation(old_live_operation),
            reconstructed.operations_with_ids().next().map(|pair| pair.0)
        );
    }

    #[test]
    fn edited_branch_removes_the_unselected_loop_body() {
        let (unit, _) = ordinary_unit(false);

        let blocks = unit.blocks_with_ids().map(|(id, _)| id).collect::<Vec<_>>();

        let [_, header, body, exit] = blocks.as_slice() else {
            panic!("test MIR must have four blocks");
        };

        let header_value = unit.block(*header).expect("header must exist").parameters()[0];

        let terminators = BTreeMap::from([(
            *header,
            MirTerminatorKind::Goto(MirEdge::new(*exit, [MirOperand::Value(header_value)])),
        )]);

        let (rewritten, mappings) = reconstruct_with_edits(
            bray_mir_construction::MirConstructionCapability::obtain(),
            &unit,
            &terminators,
            &BTreeSet::new(),
            &BTreeMap::new(),
        )
        .expect("edited MIR must reconstruct");

        assert_eq!(rewritten.validate(), Ok(()));
        assert_eq!(rewritten.blocks().len(), 3);
        assert!(rewritten.operations().is_empty());
        assert!(rewritten.storages().is_empty());
        assert_eq!(mappings.block(*body), None);
    }

    #[test]
    fn omitted_operation_removes_its_unused_storage() {
        let (unit, _) = ordinary_unit(false);

        let operation = unit.operations_with_ids().next().expect("body has a store").0;

        let storage = unit.storages_with_ids().next().expect("body has storage").0;

        let (rewritten, mappings) = reconstruct_with_edits(
            bray_mir_construction::MirConstructionCapability::obtain(),
            &unit,
            &BTreeMap::new(),
            &BTreeSet::from([operation]),
            &BTreeMap::new(),
        )
        .expect("MIR without the operation must reconstruct");

        assert_eq!(rewritten.validate(), Ok(()));
        assert!(rewritten.operations().is_empty());
        assert!(rewritten.storages().is_empty());
        assert_eq!(mappings.operation(operation), None);
        assert_eq!(mappings.storage(storage), None);
    }

    #[test]
    fn omitted_duplicate_result_remaps_its_uses_to_the_dominating_value() {
        let bound = test_bound_unit(79);
        let source = crate::MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            crate::test_support::test_target(),
        );

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let operation = MirOperationKind::Unary {
            operator: MirUnaryOperator::Not,
            operand: MirOperand::Immediate { value: MirImmediateValue::Boolean(false), ty },
        };

        let first = builder
            .push_operation(entry, source.clone(), operation.clone(), Some(ty))
            .expect("first result must fit");

        let second = builder
            .push_operation(entry, source.clone(), operation, Some(ty))
            .expect("second result must fit");

        builder.set_terminator(
            entry,
            source,
            MirTerminatorKind::Return {
                value: Some(MirOperand::Value(second.result().expect("duplicate has a result"))),
            },
        );

        let unit = builder.finish(entry);

        let aliases = BTreeMap::from([(
            second.result().expect("duplicate has a result"),
            first.result().expect("first has a result"),
        )]);

        let (rewritten, mappings) = reconstruct_with_edits(
            bray_mir_construction::MirConstructionCapability::obtain(),
            &unit,
            &BTreeMap::new(),
            &BTreeSet::from([second.operation()]),
            &aliases,
        )
        .expect("value alias must reconstruct");

        assert_eq!(rewritten.validate(), Ok(()));
        assert_eq!(rewritten.operations().len(), 1);
        assert_eq!(mappings.operation(second.operation()), None);

        let MirTerminatorKind::Return { value: Some(MirOperand::Value(returned)) } =
            rewritten.block(rewritten.entry()).expect("entry exists").terminator().kind()
        else {
            panic!("rebuilt return must use a value");
        };

        assert_eq!(Some(*returned), mappings.value(first.result().expect("first has a result")));
    }

    #[test]
    fn reconstruction_preserves_panic_and_cleanup_successors() {
        let bound = test_bound_unit(42);
        let source = crate::MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            crate::test_support::test_target(),
        );

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let cancellation = push_block(&mut builder, source.clone(), MirBlockKind::CleanupBroadcast);

        let lifecycle = push_block(&mut builder, source.clone(), MirBlockKind::LifecycleResolution);

        builder.set_terminator(
            entry,
            source.clone(),
            MirTerminatorKind::Panic {
                report: immediate(ty),
                cleanup: MirCleanupEdge::new(MirCleanupPhase::TaskCancellation, MirEdge::new(cancellation, [])),
            },
        );

        builder.set_terminator(
            cancellation,
            source.clone(),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, []),
            )),
        );

        builder.set_terminator(lifecycle, source, MirTerminatorKind::Return { value: None });

        assert_round_trip(builder.finish(entry));
    }

    #[test]
    fn reconstruction_preserves_inline_assembly_targets() {
        let bound = test_bound_unit(43);
        let source = crate::MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();
        let constant = crate::test_support::test_constant_value();

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            crate::test_support::test_target(),
        );

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let normal = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let alternate = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let output = builder
            .push_block_parameter(normal, source.clone(), ty)
            .unwrap_or_else(|error| panic!("assembly output must be valid: {error:?}"));

        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        operands[0] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Label,
            ty,
            None,
            None,
            None,
            None,
            None,
            0,
            5,
        ));

        let contract =
            InlineAssemblyContract::try_new(constant, constant, constant, constant, constant, operands, 1, "", "label")
                .unwrap_or_else(|error| panic!("test assembly contract must validate: {error:?}"));

        builder.set_terminator(
            entry,
            source.clone(),
            MirTerminatorKind::InlineAssembly(Box::new(MirInlineAssemblyTerminator::new(
                contract,
                immediate(ty),
                ty,
                ty,
                normal,
                [alternate],
                [],
            ))),
        );

        builder.set_terminator(
            normal,
            source.clone(),
            MirTerminatorKind::Return { value: Some(MirOperand::Value(output)) },
        );

        builder.set_terminator(alternate, source, MirTerminatorKind::Return { value: None });

        assert_round_trip(builder.finish(entry));
    }

    #[test]
    fn reconstruction_retains_every_frame_entry_and_initialized_storage() {
        let bound = test_bound_unit(44);
        let source = crate::MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();
        let frame = ProtectedAsyncFrameId::new([11; 32]);
        let abi = RuntimeAbiVersion::new(1, 0);

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::ProtectedAsyncFrame(frame),
            crate::test_support::test_target(),
        );

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let resume = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let external_resume = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let broadcast = push_block(&mut builder, source.clone(), MirBlockKind::CleanupBroadcast);

        builder.set_terminator(broadcast, source.clone(), MirTerminatorKind::Return { value: None });

        let cancellation = push_block(&mut builder, source.clone(), MirBlockKind::CleanupBroadcast);

        let lifecycle = push_block(&mut builder, source.clone(), MirBlockKind::LifecycleResolution);

        let storage = builder
            .push_storage(source.clone(), MirStorageKind::CurrentFrame, ty)
            .unwrap_or_else(|error| panic!("frame storage must be valid: {error:?}"));

        builder
            .push_operation(
                entry,
                source.clone(),
                MirOperationKind::Async(MirAsyncOperation::ResumeFrame {
                    frame,
                    state: MirFrameStateId::new(0),
                    storage,
                    runtime: MirRuntimeReference::new(RuntimeAbiRole::FrameResume, abi),
                }),
                None,
            )
            .unwrap_or_else(|error| panic!("frame resume must be valid: {error:?}"));

        builder.set_terminator(
            entry,
            source.clone(),
            MirTerminatorKind::Suspend {
                kind: MirSuspensionKind::Yield,
                payload: None,
                resume_state: MirFrameStateId::new(1),
                resume: MirEdge::new(resume, []),
                cancellation: MirCleanupEdge::new(MirCleanupPhase::TaskCancellation, MirEdge::new(cancellation, [])),
                registration: MirRuntimeReference::new(RuntimeAbiRole::SuspensionRegistration, abi),
                wake: MirRuntimeReference::new(RuntimeAbiRole::Wake, abi),
            },
        );

        builder.set_terminator(resume, source.clone(), MirTerminatorKind::Return { value: None });

        builder.set_terminator(external_resume, source.clone(), MirTerminatorKind::Return { value: None });

        builder.set_terminator(
            cancellation,
            source.clone(),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, []),
            )),
        );

        builder.set_terminator(lifecycle, source.clone(), MirTerminatorKind::Return { value: None });

        builder
            .push_storage(source.clone(), MirStorageKind::FrameCompletion, ty)
            .unwrap_or_else(|error| panic!("result storage must be valid: {error:?}"));

        let retained_broadcast = push_block(&mut builder, source.clone(), MirBlockKind::CleanupBroadcast);

        builder.set_terminator(retained_broadcast, source.clone(), MirTerminatorKind::Return { value: None });

        let place = crate::MirPlace::new(storage, [], ty);

        let collection = crate::MirCleanupCollection::new(place.clone(), place.clone()).with_retention(Some(
            std::sync::Arc::new(crate::MirFrameRetention::new(
                retained_broadcast,
                [bray_runtime_interface::ExecutionLaneRequirement::SameThread],
            )),
        ));

        let cleanup_operation = builder
            .push_operation(
                lifecycle,
                source.clone(),
                MirOperationKind::Destroy { place, collection: Some(Box::new(collection)) },
                None,
            )
            .expect("fixture operation must fit its identity space")
            .operation();

        let descriptor = MirFrameDescriptor::new(
            frame,
            abi,
            ProtectedFrameAbiVersions::uniform(abi),
            ty,
            Some(MirFrameStateId::new(2)),
            [
                MirFrameState::new(MirFrameStateId::new(0), entry, crate::MirFrameRetention::new(entry, [])),
                MirFrameState::new(MirFrameStateId::new(1), resume, crate::MirFrameRetention::new(resume, [])),
                MirFrameState::new(
                    MirFrameStateId::new(2),
                    external_resume,
                    crate::MirFrameRetention::new(broadcast, [])
                        .with_completion_cleanup(true)
                        .with_operation_requirements([
                            vec![bray_runtime_interface::ExecutionLaneRequirement::SameThread],
                            vec![bray_runtime_interface::ExecutionLaneRequirement::MainThread],
                            vec![
                                bray_runtime_interface::ExecutionLaneRequirement::MainThread,
                                bray_runtime_interface::ExecutionLaneRequirement::SameThread,
                            ],
                        ]),
                ),
            ],
        )
        .unwrap_or_else(|error| panic!("frame descriptor must be valid: {error:?}"));

        builder.set_frame_descriptor(descriptor);

        let unit = builder.finish(entry);

        assert_round_trip(unit.clone());

        let (rebuilt, mappings) = reconstruct_with_edits(
            bray_mir_construction::MirConstructionCapability::obtain(),
            &unit,
            &BTreeMap::new(),
            &BTreeSet::from([cleanup_operation]),
            &BTreeMap::new(),
        )
        .expect("fixture `reconstruct_with_edits` call must succeed");

        assert_eq!(mappings.block(retained_broadcast), None);
        assert_eq!(rebuilt.validate(), Ok(()));
    }

    fn ordinary_unit(with_dead_block: bool) -> (MirUnit, Option<crate::MirBlockId>) {
        let bound = test_bound_unit(u32::from(with_dead_block) + 40);
        let source = crate::MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            crate::test_support::test_target(),
        );

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let dead = with_dead_block.then(|| push_block(&mut builder, source.clone(), MirBlockKind::Ordinary));

        let header = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let body = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let exit = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let header_value = builder
            .push_block_parameter(header, source.clone(), ty)
            .unwrap_or_else(|error| panic!("header parameter must be valid: {error:?}"));

        let body_value = builder
            .push_block_parameter(body, source.clone(), ty)
            .unwrap_or_else(|error| panic!("body parameter must be valid: {error:?}"));

        let exit_value = builder
            .push_block_parameter(exit, source.clone(), ty)
            .unwrap_or_else(|error| panic!("exit parameter must be valid: {error:?}"));

        if let Some(dead) = dead {
            let storage = builder
                .push_storage(source.clone(), MirStorageKind::Temporary, ty)
                .unwrap_or_else(|error| panic!("dead storage must be valid: {error:?}"));

            push_store(&mut builder, dead, source.clone(), storage, ty);

            builder.set_terminator(dead, source.clone(), MirTerminatorKind::Return { value: None });
        }

        let live_storage = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, ty)
            .unwrap_or_else(|error| panic!("live storage must be valid: {error:?}"));

        push_store(&mut builder, body, source.clone(), live_storage, ty);

        builder.set_terminator(
            entry,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(header, [immediate(ty)])),
        );

        builder.set_terminator(
            header,
            source.clone(),
            MirTerminatorKind::Branch {
                condition: immediate(ty),
                then_edge: MirEdge::new(body, [MirOperand::Value(header_value)]),
                else_edge: MirEdge::new(exit, [MirOperand::Value(header_value)]),
            },
        );

        builder.set_terminator(
            body,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(header, [MirOperand::Value(body_value)])),
        );

        builder.set_terminator(
            exit,
            source,
            MirTerminatorKind::Return { value: Some(MirOperand::Value(exit_value)) },
        );

        (builder.finish(entry), dead)
    }

    fn push_store(
        builder: &mut MirUnitBuilder,
        block: crate::MirBlockId,
        source: crate::MirSourceAnchor,
        storage: crate::MirStorageId,
        ty: bray_symbols::TypeId,
    ) {
        builder
            .push_operation(
                block,
                source,
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: MirPlace::new(storage, [], ty),
                    value: immediate(ty),
                },
                None,
            )
            .unwrap_or_else(|error| panic!("store operation must be valid: {error:?}"));
    }

    fn immediate(ty: bray_symbols::TypeId) -> MirOperand {
        MirOperand::Immediate { value: MirImmediateValue::Unit, ty }
    }

    fn push_block(
        builder: &mut MirUnitBuilder,
        source: crate::MirSourceAnchor,
        kind: MirBlockKind,
    ) -> crate::MirBlockId {
        builder
            .push_block(source, kind)
            .unwrap_or_else(|error| panic!("test block must be valid: {error:?}"))
    }

    fn assert_round_trip(unit: MirUnit) {
        assert_eq!(unit.validate(), Ok(()));

        let (reconstructed, _) =
            reconstruct_reachable(bray_mir_construction::MirConstructionCapability::obtain(), &unit)
                .unwrap_or_else(|error| panic!("test MIR must reconstruct: {error:?}"));

        assert_eq!(reconstructed, unit);
    }
}
