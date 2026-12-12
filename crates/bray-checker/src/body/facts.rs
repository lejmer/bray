use std::borrow::Cow;

use hashbrown::HashMap;

use bray_ir::{
    MirBlockId, MirOperationId, MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirUnit,
};
use bray_symbols::TypeId;

use super::dataflow::BodyLocation;
use super::dense::DenseIndex;

/// Identifies one move path of a body: a storage root, or a structural part of one.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MovePathId(u32);

impl DenseIndex for MovePathId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("move path identities fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX move paths"))
    }
}

/// The parts of a body's storage that can be moved and initialized one at a time.
///
/// Every storage is a root path. A projection that selects a fixed part of a value, such as a field, a tuple element or
/// the target of an owned indirection, extends a path. A dereference, an index or a slice ends it: storage behind a
/// reference is initialized because of the reference's type, and a dynamically selected element isn't a part the check
/// can track by itself. A place behind a pointer that lowering made to reach a place names the place it addresses.
#[derive(Clone, Debug)]
pub struct MovePaths {
    children: Vec<Vec<MovePathId>>,
    parents: Vec<Option<MovePathId>>,
    types: Vec<TypeId>,
    roots: Box<[MovePathId]>,
    steps: HashMap<(MovePathId, MirProjectionKind), MovePathId>,
    addresses: HashMap<MirStorageId, MirPlace>,
}

impl MovePaths {
    fn new(unit: &MirUnit) -> Self {
        let mut paths = Self {
            children: Vec::new(),
            parents: Vec::new(),
            types: Vec::new(),
            roots: Box::new([]),
            steps: HashMap::new(),
            addresses: unit
                .storages_with_ids()
                .filter_map(|(id, storage)| storage.addresses().map(|addressed| (id, addressed.clone())))
                .collect(),
        };

        let roots = unit.storages().iter().map(|storage| paths.push(None, storage.ty())).collect();

        paths.roots = roots;

        for block in unit.blocks() {
            let mut register = |storage: MirStorageId, projections: &[MirProjection], _: MirPlaceEffect| {
                paths.register(storage, projections);
            };

            for operation in block.operations() {
                let operation = unit
                    .operation(*operation)
                    .unwrap_or_else(|| panic!("MIR block lists missing operation {operation:?}"));

                operation.kind().for_each_place_effect(&mut register);
            }

            let terminator = block.terminator().kind();

            terminator.for_each_place_effect(&mut register);
            terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut register));
        }

        paths
    }

    /// Returns the number of move paths.
    pub fn len(&self) -> usize {
        self.children.len()
    }

    /// Returns whether the body has no storage.
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Returns the root path of a storage.
    pub fn root(&self, storage: MirStorageId) -> MovePathId {
        usize::try_from(storage.slot())
            .ok()
            .and_then(|slot| self.roots.get(slot))
            .copied()
            .unwrap_or_else(|| panic!("storage {storage:?} belongs to the checked body"))
    }

    /// Returns the path a place names exactly, or `None` when the place lies behind a dereference, an index or a slice.
    pub fn exact(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<MovePathId> {
        let (storage, projections) = self.addressed(storage, projections);

        projections.iter().try_fold(self.root(storage), |path, projection| {
            is_structural(projection.kind()).then(|| {
                self.steps
                    .get(&(path, projection.kind().clone()))
                    .copied()
                    .unwrap_or_else(|| panic!("projection {projection:?} of {path:?} is registered for its body"))
            })
        })
    }

    /// Returns the path a projection selects inside a path, when the body names that part.
    pub fn child(&self, path: MovePathId, projection: &MirProjectionKind) -> Option<MovePathId> {
        self.steps.get(&(path, projection.clone())).copied()
    }

    /// Returns the path directly around a path, or `None` for a storage root.
    pub fn parent(&self, path: MovePathId) -> Option<MovePathId> {
        self.parents[path.index()]
    }

    /// Returns the type of the value a path holds.
    pub fn ty(&self, path: MovePathId) -> TypeId {
        self.types[path.index()]
    }

    /// Returns the paths directly inside a path, in the order the body first names them.
    pub fn children(&self, path: MovePathId) -> &[MovePathId] {
        &self.children[path.index()]
    }

    /// Visits a path and every path inside it.
    pub fn for_each_in(&self, path: MovePathId, mut visit: impl FnMut(MovePathId)) {
        let mut pending = vec![path];

        while let Some(path) = pending.pop() {
            visit(path);

            pending.extend(&self.children[path.index()]);
        }
    }

    fn push(&mut self, parent: Option<MovePathId>, ty: TypeId) -> MovePathId {
        let path = MovePathId::from_index(self.children.len());

        self.children.push(Vec::new());
        self.parents.push(parent);
        self.types.push(ty);

        path
    }

    /// Returns the place a place names, following each pointer that lowering made to reach a place.
    fn addressed<'place>(
        &self,
        storage: MirStorageId,
        projections: &'place [MirProjection],
    ) -> (MirStorageId, Cow<'place, [MirProjection]>) {
        let mut place = (storage, Cow::Borrowed(projections));

        while let Some(addressed) = place
            .1
            .first()
            .filter(|projection| projection.kind() == &MirProjectionKind::Dereference)
            .and_then(|_| self.addresses.get(&place.0))
        {
            let projections = addressed.projections().iter().chain(&place.1[1..]).cloned().collect();

            place = (addressed.storage(), Cow::Owned(projections));
        }

        place
    }

    fn register(&mut self, storage: MirStorageId, projections: &[MirProjection]) {
        let (storage, projections) = self.addressed(storage, projections);

        let projections = projections.into_owned();
        let mut path = self.root(storage);

        for projection in projections.iter().take_while(|projection| is_structural(projection.kind())) {
            let step = (path, projection.kind().clone());

            path = match self.steps.get(&step) {
                Some(child) => *child,
                None => {
                    let child = self.push(Some(path), projection.result_type());

                    self.children[path.index()].push(child);
                    self.steps.insert(step, child);

                    child
                }
            };
        }
    }
}

/// What the body check computes once per body and every analysis shares.
#[derive(Clone, Debug)]
pub struct BodyFacts {
    order: Box<[MirBlockId]>,
    positions: Box<[Option<usize>]>,
    predecessors: Box<[Box<[MirBlockId]>]>,
    dominators: Box<[usize]>,
    operation_blocks: HashMap<MirOperationId, MirBlockId>,
    move_paths: MovePaths,
}

impl BodyFacts {
    /// Computes the facts of one body.
    pub fn new(unit: &MirUnit) -> Self {
        let order = reverse_postorder(unit);
        let mut positions = vec![None; unit.blocks().len()].into_boxed_slice();

        let mut predecessors = vec![Vec::new(); unit.blocks().len()];

        for (position, block) in order.iter().enumerate() {
            positions[block_index(*block)] = Some(position);

            successors(unit, *block).into_iter().for_each(|successor| {
                let incoming: &mut Vec<_> = &mut predecessors[block_index(successor)];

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

        Self {
            order,
            positions,
            dominators,
            operation_blocks,
            predecessors: predecessors.into_iter().map(Vec::into_boxed_slice).collect(),
            move_paths: MovePaths::new(unit),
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

    /// Returns the reachable blocks with an edge to a block, in reverse postorder.
    pub fn predecessors(&self, block: MirBlockId) -> &[MirBlockId] {
        &self.predecessors[block_index(block)]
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

    /// Returns the body's move paths.
    pub const fn move_paths(&self) -> &MovePaths {
        &self.move_paths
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

fn successors(unit: &MirUnit, block: MirBlockId) -> Vec<MirBlockId> {
    let mut successors = Vec::new();

    unit.block(block)
        .unwrap_or_else(|| panic!("successor {block:?} belongs to the checked body"))
        .terminator()
        .kind()
        .for_each_successor(|successor| successors.push(successor));

    successors
}

fn reverse_postorder(unit: &MirUnit) -> Box<[MirBlockId]> {
    let mut visited = vec![false; unit.blocks().len()];
    let mut postorder = Vec::with_capacity(unit.blocks().len());
    let mut stack = vec![(unit.entry(), successors(unit, unit.entry()), 0)];

    visited[block_index(unit.entry())] = true;

    while let Some((block, next, position)) = stack.last_mut() {
        let Some(successor) = next.get(*position).copied() else {
            postorder.push(*block);
            stack.pop();

            continue;
        };

        *position += 1;

        if !std::mem::replace(&mut visited[block_index(successor)], true) {
            stack.push((successor, successors(unit, successor), 0));
        }
    }

    postorder.reverse();

    postorder.into_boxed_slice()
}

pub(super) const fn is_structural(projection: &MirProjectionKind) -> bool {
    match projection {
        MirProjectionKind::Field(_)
        | MirProjectionKind::TupleField(_)
        | MirProjectionKind::ElementFromStart(_)
        | MirProjectionKind::ElementFromEnd(_)
        | MirProjectionKind::Variant(_)
        | MirProjectionKind::ActiveUnionPayloadField { .. }
        | MirProjectionKind::ActiveUnionPayloadElement { .. }
        | MirProjectionKind::NullableValue
        | MirProjectionKind::OwnedStorage
        | MirProjectionKind::OwnedTarget => true,
        MirProjectionKind::Dereference | MirProjectionKind::Index(_) | MirProjectionKind::Slice { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirEdge, MirStorageKind};

    use super::BodyFacts;
    use crate::body::test_support::{Body, RETURN, branch, goto};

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
