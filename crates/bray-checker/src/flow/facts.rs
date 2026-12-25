use std::collections::{BTreeMap, HashSet};

use hashbrown::HashMap;

use bray_ir::{MirBlockId, MirOperationId, MirTerminatorKind, MirUnit, MirValueId, MirValueOrigin};

use super::dataflow::BodyLocation;
use super::losses::Losses;
use super::paths::MovePaths;

/// What the flow checker computes once per body and every analysis shares.
#[derive(Clone, Debug)]
pub struct BodyFacts {
    order: Box<[MirBlockId]>,
    positions: Box<[Option<usize>]>,
    predecessors: Box<[Box<[MirBlockId]>]>,
    /// How many ways there are into each block, with each edge and suspension counted on its own.
    entries: Box<[usize]>,
    dominators: Box<[usize]>,
    operation_blocks: HashMap<MirOperationId, MirBlockId>,
    edges: ImplicitEdges,
    move_paths: MovePaths,
    losses: Losses,
}

impl BodyFacts {
    /// Computes the facts of one body.
    pub fn new(unit: &MirUnit) -> Self {
        let edges = ImplicitEdges {
            broadcasts: broadcasts(unit),
            handoffs: unit.receiver_handoffs(),
        };

        let order = reverse_postorder(unit, &edges);
        let mut positions = vec![None; unit.blocks().len()].into_boxed_slice();

        let mut predecessors = vec![Vec::new(); unit.blocks().len()];
        let mut entries = vec![0; unit.blocks().len()].into_boxed_slice();

        entries[block_index(unit.entry())] = 1;

        for (position, block) in order.iter().enumerate() {
            positions[block_index(*block)] = Some(position);

            edges.successors(unit, *block).into_iter().for_each(|successor| {
                let incoming: &mut Vec<_> = &mut predecessors[block_index(successor)];

                entries[block_index(successor)] += 1;

                if incoming.last() != Some(block) {
                    incoming.push(*block);
                }
            });
        }

        let dominators = immediate_dominators(&order, &positions, &predecessors);

        let operation_blocks = unit
            .blocks_with_ids()
            .flat_map(|(block, data)| data.operations().iter().map(move |operation| (*operation, block)))
            .collect();

        let move_paths = MovePaths::new(unit);

        // A suspended frame can continue elsewhere from the middle of a block, which its terminator doesn't name.
        let only_predecessor = |block: MirBlockId| {
            let [before] = predecessors[block_index(block)][..] else {
                return None;
            };

            let mut is_named = false;

            unit.block(before)
                .expect("a predecessor belongs to its body")
                .terminator()
                .kind()
                .for_each_successor(|successor| is_named |= successor == block);

            (is_named && entries[block_index(block)] == 1).then_some(before)
        };

        let blocks = order.iter().map(|block| (*block, only_predecessor(*block))).collect::<Vec<_>>();

        let losses = Losses::new(unit, &move_paths, &blocks);

        Self {
            order,
            positions,
            entries,
            dominators,
            operation_blocks,
            edges,
            predecessors: predecessors.into_iter().map(Vec::into_boxed_slice).collect(),
            losses,
            move_paths,
        }
    }

    /// Returns the blocks reachable from the entry, in reverse postorder.
    pub fn order(&self) -> &[MirBlockId] {
        &self.order
    }

    /// Returns a block's position in reverse postorder, or `None` when the entry can't reach it.
    pub fn position(&self, block: MirBlockId) -> Option<usize> {
        self.positions[block_index(block)]
    }

    /// Returns the first of some blocks that the entry can reach. It starts the loop that they form.
    pub(super) fn first(&self, blocks: impl IntoIterator<Item = MirBlockId>) -> MirBlockId {
        blocks
            .into_iter()
            .filter(|block| self.position(*block).is_some())
            .min_by_key(|block| self.position(*block))
            .expect("a loop has a block that the entry can reach")
    }

    /// Returns the reachable blocks with an edge to a block, in reverse postorder.
    pub fn predecessors(&self, block: MirBlockId) -> &[MirBlockId] {
        &self.predecessors[block_index(block)]
    }

    /// Returns the reachable blocks from which control can get to one of `blocks`, and those themselves, in order.
    pub(super) fn leading_to(&self, blocks: impl IntoIterator<Item = MirBlockId>) -> Vec<MirBlockId> {
        let mut open = blocks.into_iter().collect::<Vec<_>>();
        let mut leading = HashSet::new();

        while let Some(block) = open.pop() {
            if leading.insert(block) {
                open.extend(self.predecessors(block));
            }
        }

        self.order().iter().copied().filter(|block| leading.contains(block)).collect()
    }

    /// Returns how many ways there are into a block, with each edge and suspension counted on its own.
    pub(super) fn entry_count(&self, block: MirBlockId) -> usize {
        self.entries[block_index(block)]
    }

    /// Returns the block a location lies in.
    pub fn block(&self, location: BodyLocation) -> MirBlockId {
        match location {
            BodyLocation::Operation(operation) => *self
                .operation_blocks
                .get(&operation)
                .unwrap_or_else(|| panic!("{operation:?} belongs to a block of its body")),
            BodyLocation::Terminator(block) => block,
        }
    }

    /// Returns the block that defines a value of the body.
    pub(super) fn definition(&self, unit: &MirUnit, value: MirValueId) -> Option<MirBlockId> {
        Some(match unit.value(value)?.origin() {
            MirValueOrigin::BlockParameter(block) => block,
            MirValueOrigin::Operation(operation) => self.block(BodyLocation::Operation(operation)),
        })
    }

    /// Returns the block every path from the entry to a block passes last, or `None` for the entry and for blocks the
    /// entry can't reach.
    pub fn immediate_dominator(&self, block: MirBlockId) -> Option<MirBlockId> {
        let position = self.position(block)?;

        (position != 0).then(|| self.order[self.dominators[position]])
    }

    /// Returns whether every path from the entry to `block` passes `dominator`. A block dominates itself.
    pub fn dominates(&self, dominator: MirBlockId, block: MirBlockId) -> bool {
        let (Some(dominator), Some(mut position)) = (self.position(dominator), self.position(block)) else {
            return false;
        };

        // Immediate dominators come earlier in reverse postorder, so the walk stops once it passes `dominator`.
        while position > dominator {
            position = self.dominators[position];
        }

        position == dominator
    }

    /// Returns the block that cancels the tasks a frame owns while it is suspended at a location. The frame can suspend
    /// at a `Suspend` terminator, and inside an operation whose cleanup may have to wait.
    pub fn broadcast(&self, location: BodyLocation) -> Option<MirBlockId> {
        self.edges.broadcasts.get(&location).copied()
    }

    /// Returns the block where the owner of a destructor's receiver continues after the body ends in `block`.
    pub fn receiver_tail(&self, block: MirBlockId) -> Option<MirBlockId> {
        self.edges.receiver_tail(block)
    }

    /// Returns the body's move paths.
    pub const fn move_paths(&self) -> &MovePaths {
        &self.move_paths
    }

    /// Returns the places that the body takes values out of, for the storages that lose elements.
    pub(super) const fn losses(&self) -> &Losses {
        &self.losses
    }
}

/// The control flow that a body's terminators don't name.
#[derive(Clone, Debug)]
struct ImplicitEdges {
    /// The block that cancels the tasks of a frame suspended at a location.
    broadcasts: HashMap<BodyLocation, MirBlockId>,
    /// The cleanup of a destructor's receiver, after each block that ends the body.
    handoffs: BTreeMap<MirBlockId, Vec<MirBlockId>>,
}

impl ImplicitEdges {
    fn receiver_tail(&self, block: MirBlockId) -> Option<MirBlockId> {
        self.handoffs.get(&block).map(|tail| tail[0])
    }

    /// Returns the blocks that can run after a block or while the frame is suspended in it.
    fn successors(&self, unit: &MirUnit, block: MirBlockId) -> Vec<MirBlockId> {
        let mut successors = Vec::new();

        let data = unit
            .block(block)
            .unwrap_or_else(|| panic!("successor {block:?} belongs to the checked body"));

        data.terminator()
            .kind()
            .for_each_successor(|successor| successors.push(successor));

        successors.extend(self.receiver_tail(block));

        if !self.broadcasts.is_empty() {
            let suspensions = data
                .operations()
                .iter()
                .map(|operation| BodyLocation::Operation(*operation))
                .chain([BodyLocation::Terminator(block)]);

            successors.extend(suspensions.filter_map(|location| self.broadcasts.get(&location).copied()));
        }

        successors
    }
}

pub(super) fn block_index(block: MirBlockId) -> usize {
    usize::try_from(block.slot()).expect("block slots fit in usize")
}

/// Finds each reachable block's immediate dominator, by position in reverse postorder.
///
/// Each pass intersects the dominators of a block's processed predecessors, walking both up the current tree until they
/// meet. Reverse postorder visits a predecessor of every block before the block, so the passes converge.
fn immediate_dominators(
    order: &[MirBlockId],
    positions: &[Option<usize>],
    predecessors: &[Vec<MirBlockId>],
) -> Box<[usize]> {
    const UNPROCESSED: usize = usize::MAX;

    let mut dominators = vec![UNPROCESSED; order.len()];
    let mut changed = true;

    dominators[0] = 0;

    while changed {
        changed = false;

        for position in 1..order.len() {
            let dominator = predecessors[block_index(order[position])]
                .iter()
                .map(|predecessor| positions[block_index(*predecessor)].expect("predecessors are reachable"))
                .filter(|predecessor| dominators[*predecessor] != UNPROCESSED)
                .reduce(|mut first, mut second| {
                    while first != second {
                        while first > second {
                            first = dominators[first];
                        }

                        while second > first {
                            second = dominators[second];
                        }
                    }

                    first
                })
                .expect("a reachable block has a predecessor earlier in reverse postorder");

            if dominators[position] != dominator {
                dominators[position] = dominator;
                changed = true;
            }
        }
    }

    dominators.into_boxed_slice()
}

/// Finds the broadcast block of every location where the body's frame can suspend.
fn broadcasts(unit: &MirUnit) -> HashMap<BodyLocation, MirBlockId> {
    let mut broadcasts = HashMap::new();

    let Some(descriptor) = unit.frame_descriptor() else {
        return broadcasts;
    };

    for (block, data) in unit.blocks_with_ids() {
        if let MirTerminatorKind::Suspend { resume_state, .. } = data.terminator().kind() {
            let state = descriptor
                .states()
                .iter()
                .find(|state| state.state() == *resume_state)
                .unwrap_or_else(|| panic!("{block:?} suspends into state {resume_state:?} of its frame"));

            broadcasts.insert(BodyLocation::Terminator(block), state.retention().broadcast());
        }
    }

    for (id, operation) in unit.operations_with_ids() {
        operation.kind().for_each_retained_block(|broadcast| {
            broadcasts.insert(BodyLocation::Operation(id), broadcast);
        });
    }

    broadcasts
}

fn reverse_postorder(unit: &MirUnit, edges: &ImplicitEdges) -> Box<[MirBlockId]> {
    let mut visited = vec![false; unit.blocks().len()];
    let mut postorder = Vec::with_capacity(unit.blocks().len());
    let mut stack = vec![(unit.entry(), edges.successors(unit, unit.entry()), 0)];

    visited[block_index(unit.entry())] = true;

    while let Some((block, next, position)) = stack.last_mut() {
        let Some(successor) = next.get(*position).copied() else {
            postorder.push(*block);
            stack.pop();

            continue;
        };

        *position += 1;

        if !std::mem::replace(&mut visited[block_index(successor)], true) {
            stack.push((successor, edges.successors(unit, successor), 0));
        }
    }

    postorder.reverse();

    postorder.into_boxed_slice()
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirEdge, MirStorageKind};

    use super::BodyFacts;
    use crate::flow::test_support::{Body, RETURN, branch, goto};

    #[test]
    fn a_branch_and_its_join_are_dominated_by_the_block_that_branches() {
        let mut body = Body::new();
        let condition = body.storage(MirStorageKind::Parameter(0));

        let [entry, then, otherwise, join] = [body.block(), body.block(), body.block(), body.block()];

        body.end(entry, branch(&condition, MirEdge::new(then, []), MirEdge::new(otherwise, [])));
        body.end(then, goto(join));
        body.end(otherwise, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);
        let facts = BodyFacts::new(&unit);

        assert_eq!(facts.immediate_dominator(entry), None);

        assert_eq!(facts.immediate_dominator(then), Some(entry));

        assert_eq!(facts.immediate_dominator(join), Some(entry));

        assert!(facts.dominates(entry, join) && facts.dominates(join, join));

        assert!(!facts.dominates(then, join) && !facts.dominates(then, otherwise));
    }

    #[test]
    fn a_loop_header_dominates_its_body_and_exit() {
        let mut body = Body::new();
        let condition = body.storage(MirStorageKind::Parameter(0));

        let [entry, header, looped, exit, unreachable] = [
            body.block(),
            body.block(),
            body.block(),
            body.block(),
            body.block(),
        ];

        body.end(entry, goto(header));
        body.end(header, branch(&condition, MirEdge::new(looped, []), MirEdge::new(exit, [])));
        body.end(looped, goto(header));
        body.end(exit, RETURN);
        body.end(unreachable, goto(exit));

        let unit = body.finish(entry);
        let facts = BodyFacts::new(&unit);

        assert_eq!(facts.immediate_dominator(looped), Some(header));

        assert_eq!(facts.immediate_dominator(exit), Some(header));

        assert!(facts.dominates(header, looped) && !facts.dominates(looped, header));

        assert_eq!(facts.immediate_dominator(unreachable), None);

        assert!(!facts.dominates(entry, unreachable));
    }
}
