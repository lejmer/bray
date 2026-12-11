use hashbrown::HashMap;

use bray_ir::{MirBlockId, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirUnit};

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
/// Every storage is a root path. A projection that selects a fixed part of a value, such as a field or a tuple element,
/// extends a path. A dereference, an index or a slice ends it: storage behind a reference is initialized because of the
/// reference's type, and a dynamically selected element isn't a part the check can track by itself.
#[derive(Clone, Debug)]
pub struct MovePaths {
    children: Vec<Vec<MovePathId>>,
    roots: Box<[MovePathId]>,
    steps: HashMap<(MovePathId, MirProjectionKind), MovePathId>,
}

impl MovePaths {
    fn new(unit: &MirUnit) -> Self {
        let mut paths = Self {
            children: Vec::new(),
            roots: Box::new([]),
            steps: HashMap::new(),
        };

        let roots = unit.storages().iter().map(|_| paths.push()).collect();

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
        projections.iter().try_fold(self.root(storage), |path, projection| {
            is_structural(projection.kind()).then(|| {
                self.steps
                    .get(&(path, projection.kind().clone()))
                    .copied()
                    .unwrap_or_else(|| panic!("projection {projection:?} of {path:?} is registered for its body"))
            })
        })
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

    fn push(&mut self) -> MovePathId {
        let path = MovePathId::from_index(self.children.len());

        self.children.push(Vec::new());

        path
    }

    fn register(&mut self, storage: MirStorageId, projections: &[MirProjection]) {
        let mut path = self.root(storage);

        for projection in projections.iter().take_while(|projection| is_structural(projection.kind())) {
            let step = (path, projection.kind().clone());

            path = match self.steps.get(&step) {
                Some(child) => *child,
                None => {
                    let child = self.push();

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

        Self {
            order,
            positions,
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

    /// Returns the body's move paths.
    pub const fn move_paths(&self) -> &MovePaths {
        &self.move_paths
    }
}

pub(super) fn block_index(block: MirBlockId) -> usize {
    usize::try_from(block.slot()).expect("block slots fit in usize")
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

const fn is_structural(projection: &MirProjectionKind) -> bool {
    match projection {
        MirProjectionKind::Field(_)
        | MirProjectionKind::TupleField(_)
        | MirProjectionKind::ElementFromStart(_)
        | MirProjectionKind::ElementFromEnd(_)
        | MirProjectionKind::Variant(_)
        | MirProjectionKind::ActiveUnionPayloadField { .. }
        | MirProjectionKind::ActiveUnionPayloadElement { .. }
        | MirProjectionKind::NullableValue
        | MirProjectionKind::OwnedStorage => true,
        MirProjectionKind::Dereference | MirProjectionKind::Index(_) | MirProjectionKind::Slice { .. } => false,
    }
}
