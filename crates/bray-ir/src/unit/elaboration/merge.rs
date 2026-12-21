use std::collections::{BTreeMap, BTreeSet};

use crate::unit::local_id_remap::{MirLocalIdMapping, remap_operand_ids};
use crate::unit::reconstruction::rebuild_unit;
use crate::{
    MirBlock, MirBlockId, MirCapacityError, MirOperand, MirRequiredProof, MirStorageId, MirTerminatorKind, MirUnit,
    MirValueId,
};

/// Joins each block that only continues at another one with that block, when nothing else reaches it.
///
/// Lowering starts a block wherever control flow might meet. Where none does, the split only hides from later steps
/// that a failure leaves the body unchanged or that a value never changes.
///
/// # Errors
///
/// Returns an error when the joined body does not fit its identity spaces.
pub(super) fn merge_blocks(unit: MirUnit) -> Result<MirUnit, MirCapacityError> {
    let merge = Merge::new(&unit);

    if merge.runs.iter().all(|run| run.len() == 1) {
        return Ok(unit);
    }

    merge.rebuild()
}

/// The runs of blocks that become one block each, and what the identities of the body turn into.
struct Merge<'unit> {
    unit: &'unit MirUnit,
    runs: Vec<Vec<MirBlockId>>,
    /// The joined block that starts with a block. A block inside a run has none.
    blocks: BTreeMap<MirBlockId, MirBlockId>,
    /// The new identity of each value that the joined body still computes.
    values: BTreeMap<MirValueId, MirValueId>,
    /// The argument that each parameter inside a run always received, in the identities of the old body.
    arguments: BTreeMap<MirValueId, MirOperand>,
}

impl MirLocalIdMapping for Merge<'_> {
    fn block(&self, old: MirBlockId) -> MirBlockId {
        self.blocks[&old]
    }

    fn storage(&self, old: MirStorageId) -> MirStorageId {
        old
    }

    fn value(&self, old: MirValueId) -> MirValueId {
        self.values[&old]
    }

    fn remap_operand(&self, operand: &mut MirOperand) {
        if let MirOperand::Value(value) = operand
            && let Some(argument) = self.arguments.get(value)
        {
            *operand = argument.clone();

            return self.remap_operand(operand);
        }

        remap_operand_ids(operand, self);
    }
}

impl<'unit> Merge<'unit> {
    fn new(unit: &'unit MirUnit) -> Self {
        let entered = entered_blocks(unit);

        let mut merge = Self {
            unit,
            runs: Vec::new(),
            blocks: BTreeMap::new(),
            values: BTreeMap::new(),
            arguments: BTreeMap::new(),
        };

        // A run starts at each block that no other block continues into alone.
        let inner = unit
            .blocks_with_ids()
            .filter_map(|(id, block)| merge.continuation(&entered, id, block))
            .collect::<BTreeSet<_>>();

        for (start, block) in unit.blocks_with_ids().filter(|(id, _)| !inner.contains(id)) {
            let slot = u32::try_from(merge.runs.len()).expect("a joined body has no more blocks than before");

            merge.blocks.insert(start, MirBlockId::from_slot(unit.unit(), slot));

            for parameter in block.parameters() {
                merge.number(*parameter);
            }

            let mut run = vec![start];
            let mut current = (start, block);

            loop {
                for operation in current.1.operations() {
                    let operation = unit.operation(*operation).expect("a block lists operations of its body");

                    if let Some(result) = operation.result() {
                        merge.number(result);
                    }
                }

                let Some(next) = merge.continuation(&entered, current.0, current.1) else {
                    break;
                };

                let MirTerminatorKind::Goto(edge) = current.1.terminator().kind() else {
                    unreachable!("only a jump continues a run");
                };

                current = (next, unit.block(next).expect("an edge reaches a block of its body"));

                merge
                    .arguments
                    .extend(current.1.parameters().iter().copied().zip(edge.arguments().iter().cloned()));

                run.push(next);
            }

            merge.runs.push(run);
        }

        merge
    }

    /// Gives a value that the joined body still computes its new identity.
    fn number(&mut self, old: MirValueId) {
        let slot = u32::try_from(self.values.len()).expect("a joined body has no more values than before");

        self.values.insert(old, MirValueId::from_slot(self.unit.unit(), slot));
    }

    /// Returns the block that joins `block`, if it jumps to one that nothing else enters.
    fn continuation(
        &self,
        entered: &BTreeMap<MirBlockId, usize>,
        id: MirBlockId,
        block: &MirBlock,
    ) -> Option<MirBlockId> {
        let MirTerminatorKind::Goto(edge) = block.terminator().kind() else {
            return None;
        };

        // Cleanup that can suspend expands into the blocks that follow it, so it stays the last operation of its block.
        let suspends = block.operations().last().is_some_and(|operation| {
            let operation = self.unit.operation(*operation).expect("a block lists operations of its body");

            operation
                .kind()
                .cleanup_collection()
                .is_some_and(|collection| collection.retention().is_some())
        });

        if suspends {
            return None;
        }

        let target = self.unit.block(edge.target()).expect("an edge reaches a block of its body");

        // An argument that reads storage does so once, before the block it enters does anything.
        let reads = edge
            .arguments()
            .iter()
            .any(|argument| matches!(argument, MirOperand::Copy(_) | MirOperand::Move(_)));

        (edge.target() != id
            && entered[&edge.target()] == 1
            && target.kind() == block.kind()
            && (!reads || only_exits(target)))
        .then_some(edge.target())
    }

    fn rebuild(&self) -> Result<MirUnit, MirCapacityError> {
        let mut joined = rebuild_unit(self.unit, &self.runs, |_| true, &BTreeSet::new(), &BTreeMap::new(), self)?;

        // Joining only appends blocks that nothing else reaches, and no step changes an iterated range before
        // the block that takes its first element ends.
        joined.required_proofs = self
            .runs
            .iter()
            .filter_map(|run| {
                self.unit
                    .required_proofs()
                    .iter()
                    .find(|(block, _)| run.contains(block))
                    .map(|(_, proof)| {
                        let mut proof = proof.clone();

                        if let MirRequiredProof::ElementsFillArray { count, .. } = &mut proof {
                            self.remap_operand(count);
                        }

                        (self.blocks[&run[0]], proof)
                    })
            })
            .collect();

        if let Err(error) = joined.validate() {
            panic!("joining blocks must produce a valid unit for {:?}: {error}", self.unit.key());
        }

        Ok(joined)
    }
}

/// Returns whether a block does nothing but leave the body.
fn only_exits(block: &MirBlock) -> bool {
    let mut exits = block.operations().is_empty();

    block.terminator().kind().for_each_successor(|_| exits = false);

    exits
}

/// Counts the ways into each block, including those that no terminator names.
fn entered_blocks(unit: &MirUnit) -> BTreeMap<MirBlockId, usize> {
    let mut entered = unit.blocks_with_ids().map(|(id, _)| (id, 0)).collect::<BTreeMap<_, _>>();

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

    for operation in unit.operations() {
        operation.kind().for_each_retained_block(&mut keep);
    }

    for block in unit.blocks() {
        block
            .terminator()
            .kind()
            .for_each_successor(|target| *entered.entry(target).or_default() += 1);
    }

    entered
}
