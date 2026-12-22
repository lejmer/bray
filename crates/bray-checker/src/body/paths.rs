use std::borrow::Cow;

use hashbrown::{HashMap, HashSet};

use bray_ir::{
    MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirUnit, MirUnitId, named_place,
};
use bray_symbols::TypeId;

use super::dense::DenseIndex;

/// Identifies one move path of a body: a storage root, or a part of one.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MovePathId(u32);

impl DenseIndex for MovePathId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("move path ids fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX move paths"))
    }
}

/// How a move path is reached from the path around it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PathStep {
    /// A fixed part: a field, a tuple element, a payload part, the element at a fixed position from the start of an
    /// array, or a part of an owned indirection.
    Part(MirProjectionKind),
    /// Any element of an array.
    Elements,
}

impl PathStep {
    /// Returns the step a projection takes, or `None` when the projection leaves the value: storage behind a
    /// dereference is initialized because of the reference's type, and a slice is a view.
    fn of(projection: &MirProjectionKind) -> Option<Self> {
        match projection {
            MirProjectionKind::Index(_) | MirProjectionKind::ElementFromEnd(_) => Some(Self::Elements),
            MirProjectionKind::Dereference | MirProjectionKind::Slice { .. } => None,
            other => Some(Self::Part(other.clone())),
        }
    }

    /// Returns whether the step selects an element of an array.
    pub const fn is_element(&self) -> bool {
        matches!(self, Self::Elements | Self::Part(MirProjectionKind::ElementFromStart(_)))
    }
}

/// How an effect on a place reaches a move path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathReach {
    /// The place is the path.
    Exactly,
    /// The place may be the path, as another element of the same array may be. The path keeps what it held, and gains
    /// what the effect leaves.
    Maybe,
    /// The place may be a part of the path that the body doesn't name separately. Only the path's own state gains what
    /// the effect leaves.
    MaybeInside,
}

/// The parts of a body's storage that can be moved and initialized one at a time.
///
/// Every storage is a root path. A projection that selects a fixed part of a value, such as a field, a tuple element,
/// the element at a fixed position from the start of an array, or the target of an owned indirection, extends a path.
/// An array whose elements the body names has one more path for any element. An element at a run-time index or counted
/// from the end reaches only that path, and it has a counterpart of each part the body names below an element at a
/// fixed position, so each part of an element has one path for every element. A dereference or a slice ends a path. A
/// place behind a pointer that lowering made to reach a place names the place it addresses.
#[derive(Clone, Debug)]
pub struct MovePaths {
    children: Vec<Vec<MovePathId>>,
    parents: Vec<Option<MovePathId>>,
    steps_from_parent: Vec<Option<PathStep>>,
    types: Vec<TypeId>,
    roots: Box<[MovePathId]>,
    steps: HashMap<(MovePathId, PathStep), MovePathId>,
    addresses: HashMap<MirStorageId, MirPlace>,
    /// The storages that lose elements which the body doesn't name, at a run-time index or counted from the end.
    loses_any_element: HashSet<MirStorageId>,
}

impl MovePaths {
    pub(super) fn new(unit: &MirUnit) -> Self {
        let mut paths = Self {
            children: Vec::new(),
            parents: Vec::new(),
            steps_from_parent: Vec::new(),
            types: Vec::new(),
            roots: Box::new([]),
            steps: HashMap::new(),
            addresses: unit
                .storages_with_ids()
                .filter_map(|(id, storage)| storage.addresses().map(|addressed| (id, addressed.clone())))
                .collect(),
            loses_any_element: HashSet::new(),
        };

        let roots = unit.storages().iter().map(|storage| paths.push(None, storage.ty())).collect();

        paths.roots = roots;

        for block in unit.blocks() {
            let mut register = |storage: MirStorageId, projections: &[MirProjection], effect: MirPlaceEffect| {
                paths.register(storage, projections, effect);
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

        paths.add_element_paths();

        paths
    }

    /// Returns the place a place names through the pointers that lowering made to reach places.
    pub(super) fn named<'place>(
        &'place self,
        storage: MirStorageId,
        projections: &'place [MirProjection],
    ) -> (MirStorageId, Cow<'place, [MirProjection]>) {
        named_place(|storage| self.addresses.get(&storage), storage, projections)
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

    /// Returns the path a place names exactly, or `None` when the place lies behind a dereference or a slice, or is an
    /// element at a run-time index or counted from the end.
    pub fn exact(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<MovePathId> {
        self.find(storage, projections)
            .filter(|(_, through_elements)| !through_elements)
            .map(|(path, _)| path)
    }

    /// Returns the path a place names exactly, like `exact`, when the body has a path for every part on the way to it. A
    /// place made up from parts of other places may have none.
    pub fn registered(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<MovePathId> {
        let (storage, projections) = self.named(storage, projections);

        projections.iter().try_fold(self.root(storage), |path, projection| {
            let step = PathStep::of(projection.kind()).filter(|step| *step != PathStep::Elements)?;

            self.steps.get(&(path, step)).copied()
        })
    }

    /// Returns the path that holds the state of the value in a place: the path the place names exactly, or for an
    /// element at a run-time index or counted from the end, the path for any element. `None` when the place lies behind
    /// a dereference or a slice.
    pub fn holding(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<MovePathId> {
        self.find(storage, projections).map(|(path, _)| path)
    }

    /// Returns the last path on the way to a place whose state the body tracks, and the number of projections that lead
    /// to it. `storage` and `projections` name the place without lowering's pointers. A place that only a declaration
    /// names, such as the field that a call lends, can lie below the paths of the body.
    pub(super) fn leading_to(&self, storage: MirStorageId, projections: &[MirProjection]) -> (MovePathId, usize) {
        let mut path = self.root(storage);
        let mut tracked = 0;

        for projection in projections {
            let Some(child) = PathStep::of(projection.kind()).and_then(|step| self.steps.get(&(path, step))) else {
                break;
            };

            path = *child;
            tracked += 1;
        }

        (path, tracked)
    }

    /// Returns the place that a path names. The path for any element of an array names no single place.
    pub fn place(&self, unit: MirUnitId, path: MovePathId) -> MirPlace {
        let Some(parent) = self.parent(path) else {
            // The roots are the first paths, in the order of the body's storages.
            let slot = u32::try_from(path.index()).expect("storage slots fit in u32");

            return MirPlace::new(MirStorageId::from_slot(unit, slot), [], self.ty(path));
        };

        let Some(PathStep::Part(projection)) = self.step(path) else {
            panic!("{path:?} is the path for any element of an array, which names no single place");
        };

        self.place(unit, parent).project(projection.clone(), self.ty(path))
    }

    /// Returns the path a projection selects inside a path, when the body names that part.
    pub fn child(&self, path: MovePathId, projection: &MirProjectionKind) -> Option<MovePathId> {
        self.steps.get(&(path, PathStep::of(projection)?)).copied()
    }

    /// Returns the path for any element of an array path, when the body names its elements.
    pub fn elements(&self, path: MovePathId) -> Option<MovePathId> {
        self.steps.get(&(path, PathStep::Elements)).copied()
    }

    /// Returns whether a storage can lose an element that the body doesn't name.
    pub(super) fn loses_any_element(&self, storage: MirStorageId) -> bool {
        self.loses_any_element.contains(&storage)
    }

    /// Returns the path directly around a path, or `None` for a storage root.
    pub fn parent(&self, path: MovePathId) -> Option<MovePathId> {
        self.parents[path.index()]
    }

    /// Returns how a path is reached from the path around it, or `None` for a storage root.
    pub fn step(&self, path: MovePathId) -> Option<&PathStep> {
        self.steps_from_parent[path.index()].as_ref()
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

    /// Returns the path that stands for the same part of every element: each step to the element at a fixed position
    /// becomes the step to any element.
    pub fn for_every_element(&self, path: MovePathId) -> MovePathId {
        let mut steps = Vec::new();
        let mut root = path;

        while let Some(parent) = self.parents[root.index()] {
            steps.push(
                self.steps_from_parent[root.index()]
                    .clone()
                    .expect("a path inside another has a step"),
            );

            root = parent;
        }

        steps.into_iter().rev().fold(root, |path, step| {
            let step = match step {
                PathStep::Part(MirProjectionKind::ElementFromStart(_)) => PathStep::Elements,
                step => step,
            };

            *self
                .steps
                .get(&(path, step))
                .unwrap_or_else(|| panic!("each part of an element of {path:?} has a path for every element"))
        })
    }

    /// Visits each path an effect on a place may reach, with how it reaches the path. Returns `false` without a visit
    /// when the place lies behind a dereference or a slice.
    ///
    /// An element at a fixed position from the start reaches its own path exactly and the path for any element maybe.
    /// An element at a run-time index or counted from the end maybe reaches the path for any element and each element at
    /// a fixed position. Where a maybe reached element has no path for the part the place names, the effect maybe
    /// reaches inside the deepest path that it has.
    pub fn reach(
        &self,
        storage: MirStorageId,
        projections: &[MirProjection],
        mut visit: impl FnMut(MovePathId, PathReach),
    ) -> bool {
        let (storage, projections) = self.named(storage, projections);

        let Some(steps) = projections
            .iter()
            .map(|projection| PathStep::of(projection.kind()))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };

        self.reach_from(self.root(storage), &steps, true, &mut visit);

        true
    }

    fn reach_from(
        &self,
        path: MovePathId,
        steps: &[PathStep],
        exact: bool,
        visit: &mut impl FnMut(MovePathId, PathReach),
    ) {
        let Some((step, rest)) = steps.split_first() else {
            visit(
                path,
                if exact {
                    PathReach::Exactly
                } else {
                    PathReach::Maybe
                },
            );

            return;
        };

        match step {
            PathStep::Elements => {
                let elements = self.children[path.index()]
                    .iter()
                    .copied()
                    .filter(|child| self.step(*child).is_some_and(PathStep::is_element))
                    .collect::<Vec<_>>();

                if elements.is_empty() {
                    assert!(!exact, "{path:?} has a path for any element, which the body names");

                    visit(path, PathReach::MaybeInside);
                }

                for element in elements {
                    self.reach_from(element, rest, false, visit);
                }
            }
            PathStep::Part(projection) => {
                match self.steps.get(&(path, step.clone())) {
                    Some(child) => self.reach_from(*child, rest, exact, visit),
                    None => {
                        assert!(!exact, "{path:?} has a path for {projection:?}, which the body names");

                        visit(path, PathReach::MaybeInside);
                    }
                }

                if let (MirProjectionKind::ElementFromStart(_), Some(elements)) = (projection, self.elements(path)) {
                    self.reach_from(elements, rest, false, visit);
                }
            }
        }
    }

    /// Returns the path a place names, and whether the walk passes the path for any element.
    fn find(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<(MovePathId, bool)> {
        let (storage, projections) = self.named(storage, projections);

        let mut through_elements = false;

        let path = projections.iter().try_fold(self.root(storage), |path, projection| {
            let step = PathStep::of(projection.kind())?;

            through_elements |= step == PathStep::Elements;

            Some(
                *self
                    .steps
                    .get(&(path, step))
                    .unwrap_or_else(|| panic!("projection {projection:?} of {path:?} is registered for its body")),
            )
        })?;

        Some((path, through_elements))
    }

    fn push(&mut self, parent: Option<MovePathId>, ty: TypeId) -> MovePathId {
        let path = MovePathId::from_index(self.children.len());

        self.children.push(Vec::new());
        self.parents.push(parent);
        self.steps_from_parent.push(None);
        self.types.push(ty);

        path
    }

    /// Returns the path a step selects inside `parent`, which it adds when the body doesn't name it yet. `added` receives
    /// a new path and its parent.
    fn step_into(&mut self, parent: MovePathId, step: PathStep, ty: TypeId, added: &mut Vec<MovePathId>) -> MovePathId {
        if let Some(child) = self.steps.get(&(parent, step.clone())) {
            return *child;
        }

        let child = self.push(Some(parent), ty);

        self.steps_from_parent[child.index()] = Some(step.clone());
        self.children[parent.index()].push(child);
        self.steps.insert((parent, step), child);
        added.extend([parent, child]);

        child
    }

    fn register(&mut self, storage: MirStorageId, projections: &[MirProjection], effect: MirPlaceEffect) {
        let (storage, projections) = self.named(storage, projections);

        let projections = projections.into_owned();
        let mut path = self.root(storage);

        for projection in &projections {
            let Some(step) = PathStep::of(projection.kind()) else {
                break;
            };

            if step == PathStep::Elements && matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::End) {
                self.loses_any_element.insert(storage);
            }

            path = self.step_into(path, step, projection.result_type(), &mut Vec::new());
        }
    }

    /// Gives each array whose elements the body names its path for any element, with a counterpart of each part the
    /// body names below an element at a fixed position.
    fn add_element_paths(&mut self) {
        let mut pending = (0..self.len()).map(MovePathId::from_index).collect::<Vec<_>>();

        while let Some(path) = pending.pop() {
            let fixed = self.children[path.index()]
                .iter()
                .copied()
                .filter(|child| {
                    matches!(self.step(*child), Some(PathStep::Part(MirProjectionKind::ElementFromStart(_))))
                })
                .collect::<Vec<_>>();

            let Some(first) = fixed.first() else {
                continue;
            };

            let elements = self.step_into(path, PathStep::Elements, self.ty(*first), &mut pending);

            for element in fixed {
                self.mirror(element, elements, &mut pending);
            }
        }
    }

    /// Adds below `into` a counterpart of each path below `from`.
    fn mirror(&mut self, from: MovePathId, into: MovePathId, added: &mut Vec<MovePathId>) {
        for child in self.children[from.index()].clone() {
            let step = self.step(child).cloned().expect("a path inside another has a step");
            let counterpart = self.step_into(into, step, self.ty(child), added);

            self.mirror(child, counterpart, added);
        }
    }
}
