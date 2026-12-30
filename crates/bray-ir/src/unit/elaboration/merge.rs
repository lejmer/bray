use std::collections::{BTreeMap, BTreeSet};

use crate::unit::reconstruction::{Aliases, Edits, reconstruct, retained_blocks};
use crate::unit::slots::PassedValues;
use crate::{MirBlockId, MirCapacityError, MirOperand, MirRequiredProof, MirTerminatorKind, MirUnit};

/// Applies edits to a body and joins each block that only continues at another one with that block, when nothing else
/// reaches it. Returns `None` when nothing changes.
///
/// Lowering starts a block wherever control flow might meet. Where none does, the split only hides from later steps
/// that a failure leaves the body unchanged or that a value never changes.
///
/// # Errors
///
/// Returns an error when the joined body does not fit its identity spaces.
pub(super) fn join_blocks(edits: Edits<'_>) -> Result<Option<MirUnit>, MirCapacityError> {
    let blocks = retained_blocks(edits);
    let entered = entered_blocks(edits, &blocks);

    // The count of a source is proven before the cursor gives its first element.
    let counting = edits
        .unit
        .required_proofs()
        .iter()
        .filter(|(_, proof)| matches!(proof, MirRequiredProof::SourceFillsArray { .. }))
        .map(|(block, _)| *block)
        .collect::<BTreeSet<_>>();

    let continuations = blocks
        .iter()
        .filter(|block| !counting.contains(block))
        .filter_map(|block| Some((*block, continuation(edits, &entered, *block)?)))
        .collect::<BTreeMap<_, _>>();

    let inner = continuations.values().map(|(next, _)| *next).collect::<BTreeSet<_>>();

    // A run starts at each block that no other block continues into alone.
    let runs = blocks
        .iter()
        .filter(|block| !inner.contains(block))
        .map(|start| {
            std::iter::successors(Some(*start), |block| continuations.get(block).map(|(next, _)| *next)).collect()
        })
        .collect::<Vec<Vec<_>>>();

    let passed = PassedValues::find(edits, &runs);

    if edits.is_empty() && passed.is_empty() && continuations.is_empty() && blocks.len() == edits.unit.blocks().len() {
        return Ok(None);
    }

    let PassedValues { mut stores, values: storages } = passed;

    stores.extend(edits.omitted);

    // Every use of a parameter inside a run takes a copy of the argument that the parameter always receives.
    let values = continuations
        .values()
        .flat_map(|(next, arguments)| edits.block(*next).parameters().iter().copied().zip(arguments.iter().cloned()))
        .collect();

    let (joined, _) = reconstruct(
        Edits { omitted: &stores, ..edits },
        &runs,
        Aliases { values, storages },
        &BTreeMap::new(),
    )?;

    Ok(Some(joined))
}

/// Returns the block that joins `block`, if it jumps to one that nothing else enters, with the arguments of the jump.
fn continuation<'unit>(
    edits: Edits<'unit>,
    entered: &BTreeMap<MirBlockId, usize>,
    block: MirBlockId,
) -> Option<(MirBlockId, &'unit [MirOperand])> {
    let MirTerminatorKind::Goto(edge) = edits.terminator(block) else {
        return None;
    };

    // Cleanup that can suspend expands into the blocks that follow it, so it stays the last operation of its block.
    let suspends = edits.operations(block).next_back().is_some_and(|(_, operation)| {
        operation
            .kind()
            .cleanup_collection()
            .is_some_and(|collection| collection.retention().is_some())
    });

    if suspends {
        return None;
    }

    // An argument that reads storage does so once, before the block it enters does anything.
    let reads = edge
        .arguments()
        .iter()
        .any(|argument| matches!(argument, MirOperand::Copy(_) | MirOperand::Move(_)));

    let target = edge.target();

    (target != block
        && entered[&target] == 1
        && edits.block(target).kind() == edits.block(block).kind()
        && (!reads || only_exits(edits, target)))
    .then_some((target, edge.arguments()))
}

/// Returns whether a block does nothing but leave the body.
fn only_exits(edits: Edits<'_>, block: MirBlockId) -> bool {
    let mut exits = edits.operations(block).next().is_none();

    edits.terminator(block).for_each_successor(|_| exits = false);

    exits
}

/// Counts the ways into each block from `blocks`, including those that no terminator names.
fn entered_blocks(edits: Edits<'_>, blocks: &[MirBlockId]) -> BTreeMap<MirBlockId, usize> {
    let unit = edits.unit;
    let mut entered = BTreeMap::new();

    // Code outside the edges needs these blocks to keep their own identity.
    let mut keep = |block: MirBlockId| *entered.entry(block).or_default() += 2;

    keep(unit.entry());

    if let Some(descriptor) = unit.frame_descriptor() {
        for state in descriptor.states() {
            keep(state.entry());
            keep(state.retention().broadcast());
        }
    }

    if let Some(continuation) = unit.cleanup_continuation() {
        keep(continuation.tail());
    }

    for (_, operation) in blocks.iter().flat_map(|block| edits.operations(*block)) {
        operation.kind().for_each_retained_block(&mut keep);
    }

    for block in blocks {
        edits
            .terminator(*block)
            .for_each_successor(|target| *entered.entry(target).or_default() += 1);
    }

    entered
}
