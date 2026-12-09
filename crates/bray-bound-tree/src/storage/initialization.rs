use std::borrow::Cow;
use std::collections::BTreeMap;

use bray_base::{Difference, PersistentMap};
use bray_symbols::TypeId;

use crate::{BoundExpressionId, StorageIdentityId, StoragePath, StorageProjection, StorageRelationship};

/// The transfers that can have emptied one place, with the type each one moved.
pub type StorageMoves = BTreeMap<BoundExpressionId, TypeId>;

/// The states that one place can be in. Joining paths keeps the states from each.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
struct PlaceStates {
    uncreated: bool,
    held: bool,
    no_payload: bool,
    moved: Option<StorageMoves>,
}

impl PlaceStates {
    const HELD: Self = Self {
        uncreated: false,
        held: true,
        no_payload: false,
        moved: None,
    };
    const UNCREATED: Self = Self {
        uncreated: true,
        held: false,
        no_payload: false,
        moved: None,
    };

    const fn is_live(&self) -> bool {
        self.held || self.no_payload || self.moved.is_some()
    }

    const fn is_absent(&self) -> bool {
        !self.held && !self.uncreated
    }

    /// An empty place can have received a value.
    const fn may_hold(&mut self) {
        if self.no_payload || self.moved.is_some() {
            self.held = true;
            self.no_payload = false;
        }
    }

    fn join(&mut self, incoming: &Self) {
        self.uncreated |= incoming.uncreated;
        self.held |= incoming.held;
        self.no_payload = (self.no_payload || incoming.no_payload) && !self.held;

        if let Some(moves) = &incoming.moved {
            self.moved.get_or_insert_default().extend(moves);
        }
    }
}

/// Places in one storage instance that can be in another state than holding a value.
type RootStates = BTreeMap<StoragePath, PlaceStates>;

/// Which storage holds a value, for whole storage instances and their components.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct StorageInitialization(PersistentMap<StorageIdentityId, RootStates>);

impl StorageInitialization {
    /// Returns the initialization after creating complete values in this storage.
    pub fn created(storage: impl IntoIterator<Item = StorageIdentityId>) -> Self {
        Self(storage.into_iter().map(|root| (root, RootStates::new())).collect())
    }

    fn uncreated(root: StorageIdentityId) -> RootStates {
        [(StoragePath::root(root), PlaceStates::UNCREATED)].into()
    }

    /// Returns the states of the whole storage instance, unless it only holds a value.
    fn whole(places: &RootStates) -> Option<&PlaceStates> {
        places
            .first_key_value()
            .filter(|(path, _)| path.projections.is_empty())
            .map(|(_, states)| states)
    }

    /// Returns the states of a place that one path recorded nothing for. A write into an absent place
    /// makes it hold a value again, so an absent enclosing place still holds none of its parts.
    fn unrecorded(places: &RootStates, path: &StoragePath) -> PlaceStates {
        (0..path.projections.len())
            .rev()
            .find_map(|length| {
                places.get(&StoragePath {
                    root: path.root,
                    projections: path.projections[..length].into(),
                })
            })
            .filter(|states| states.is_absent())
            .cloned()
            .unwrap_or(PlaceStates::HELD)
    }

    fn places(&self, root: Option<StorageIdentityId>) -> impl Iterator<Item = (&StoragePath, &PlaceStates)> + Clone {
        let selected = root.and_then(|root| self.0.get(&root));
        let all = root.is_none().then(|| self.0.values());

        selected.into_iter().chain(all.into_iter().flatten()).flatten()
    }

    /// Whether all recorded storage belongs to this unit.
    pub fn is_valid_for(&self, unit: crate::BoundUnitId) -> bool {
        self.0.keys().all(|root| root.unit() == unit) && self.places(None).all(|(path, _)| path.is_valid_for(unit))
    }

    /// Whether some path created this storage.
    pub fn is_live(&self, root: StorageIdentityId) -> bool {
        self.0
            .get(&root)
            .is_some_and(|places| Self::whole(places).is_none_or(PlaceStates::is_live))
    }

    /// Whether this storage was created with a complete value on every path.
    pub fn is_initialized(&self, root: StorageIdentityId) -> bool {
        self.0.get(&root).is_some_and(|places| Self::whole(places).is_none())
    }

    /// Whether every path that created this storage has transferred its whole value.
    pub fn is_fully_moved(&self, root: StorageIdentityId) -> bool {
        self.0
            .get(&root)
            .and_then(Self::whole)
            .is_some_and(|states| states.moved.is_some() && !states.held && !states.no_payload)
    }

    /// Returns storage that some path created.
    pub fn live(&self) -> impl Iterator<Item = StorageIdentityId> + '_ {
        self.0
            .iter()
            .filter(|(_, places)| Self::whole(places).is_none_or(PlaceStates::is_live))
            .map(|(root, _)| *root)
    }

    /// Returns places that some path has moved, with the transfers responsible.
    pub fn moves(
        &self,
        root: Option<StorageIdentityId>,
    ) -> impl Iterator<Item = (&StoragePath, &StorageMoves)> + Clone {
        self.places(root)
            .filter_map(|(path, states)| Some((path, states.moved.as_ref()?)))
    }

    /// Returns places that hold no value on any path.
    pub fn absent(&self, root: Option<StorageIdentityId>) -> impl Iterator<Item = &StoragePath> + Clone {
        self.places(root)
            .filter_map(|(path, states)| states.is_absent().then_some(path))
    }

    /// Returns absent places that are an inactive payload on some path.
    pub fn no_payload(&self, root: Option<StorageIdentityId>) -> impl Iterator<Item = &StoragePath> + Clone {
        self.places(root)
            .filter_map(|(path, states)| (states.is_absent() && states.no_payload).then_some(path))
    }

    /// Returns places that every path has moved.
    pub fn moved(&self, root: Option<StorageIdentityId>) -> impl Iterator<Item = &StoragePath> + Clone {
        self.places(root)
            .filter_map(|(path, states)| (states.is_absent() && !states.no_payload).then_some(path))
    }

    /// Whether this exact place holds no value on any path.
    pub fn is_absent(&self, path: &StoragePath) -> bool {
        self.0
            .get(&path.root)
            .and_then(|places| places.get(path))
            .is_some_and(PlaceStates::is_absent)
    }

    fn update(&mut self, path: StoragePath, change: impl FnOnce(&mut PlaceStates)) {
        let places = self.0.entry(path.root).or_insert_with(|| Self::uncreated(path.root));
        let mut states = places.remove(&path).unwrap_or(PlaceStates::HELD);

        change(&mut states);

        if states != PlaceStates::HELD {
            places.insert(path, states);
        }
    }

    /// Records that this storage was created with a complete value.
    pub fn create(&mut self, root: StorageIdentityId) {
        self.0.insert(root, RootStates::new());
    }

    /// Records that a path has put values into part of this storage.
    pub fn may_hold(&mut self, root: StorageIdentityId) {
        self.update(StoragePath::root(root), |states| states.held = true);
    }

    /// Records that reserved storage now holds a complete value. Its payload observations still apply.
    pub fn complete(&mut self, root: StorageIdentityId) {
        self.update(StoragePath::root(root), |states| *states = PlaceStates::HELD);
    }

    /// Forgets storage whose lifetime ended.
    pub fn remove(&mut self, root: StorageIdentityId) {
        self.0.remove(&root);
    }

    /// Forgets storage that no path has created.
    pub fn retain_live(&mut self) {
        let ended = self.0.keys().copied().filter(|root| !self.is_live(*root)).collect::<Vec<_>>();

        for root in ended {
            self.remove(root);
        }
    }

    /// Records a write. An uncertain write cannot prove initialization, but the place can now hold a value.
    pub fn initialize(&mut self, path: &StoragePath) {
        let exact = path.is_exact();

        if exact && path.projections.is_empty() {
            return self.create(path.root);
        }

        if self.0.get(&path.root).is_none_or(BTreeMap::is_empty) {
            return;
        }

        let places = self.0.get_mut(&path.root).expect("the written storage has recorded states");

        places.retain(|place, states| {
            if exact && path.contains(place) {
                return false;
            }

            if StorageProjection::relationship(&path.projections, &place.projections) != StorageRelationship::Disjoint {
                states.may_hold();
            }

            *states != PlaceStates::HELD
        });
    }

    /// Records a transfer out of this place. Storage that no path created has no value to transfer.
    pub fn record_move(&mut self, path: StoragePath, origin: BoundExpressionId, ty: TypeId, definite: bool) {
        if !self.is_live(path.root) {
            return;
        }

        let exact = definite && path.is_exact();

        self.update(path, |states| {
            if exact {
                *states = PlaceStates { moved: states.moved.take(), ..Default::default() };
            }

            states.moved.get_or_insert_default().insert(origin, ty);
        });
    }

    /// Records that a checked transfer took the whole value.
    pub fn move_whole(&mut self, root: StorageIdentityId) {
        if !self.is_live(root) {
            return;
        }

        self.update(StoragePath::root(root), |states| {
            *states = PlaceStates {
                moved: Some(StorageMoves::new()),
                ..Default::default()
            };
        });
    }

    /// Records that this payload is inactive. An earlier move still explains the missing value.
    pub fn mark_no_payload(&mut self, path: StoragePath) {
        if !self.is_live(path.root) {
            return;
        }

        self.update(path, |states| {
            if !states.is_absent() {
                *states = PlaceStates {
                    no_payload: true,
                    moved: states.moved.take(),
                    ..Default::default()
                };
            }
        });
    }

    /// Drops observed payload absence that a mutation can have changed.
    pub fn invalidate_payloads(&mut self, invalidates: impl Fn(&StoragePath) -> bool) {
        let invalidated = self
            .no_payload(None)
            .filter(|path| invalidates(path))
            .cloned()
            .collect::<Vec<_>>();

        for path in invalidated {
            self.update(path, PlaceStates::may_hold);
        }
    }

    /// Keeps the states that either path allows. Returns whether this added any.
    pub fn join(&mut self, incoming: &Self) -> bool {
        let mut changed = Vec::new();

        for difference in self.0.differences(&incoming.0) {
            let (root, places) = match difference {
                Difference::Left(root, left) => (root, [Some(left), None]),
                Difference::Right(root, right) => (root, [None, Some(right)]),
                Difference::Both(root, left, right) => (root, [Some(left), Some(right)]),
            };

            let [left, right] =
                places.map(|places| places.map_or_else(|| Cow::Owned(Self::uncreated(*root)), Cow::Borrowed));

            // The joined places replace the previous ones only if they differ.
            let mut joined = left.as_ref().clone();

            for path in right.keys() {
                joined.entry(path.clone()).or_insert_with(|| Self::unrecorded(&left, path));
            }

            joined.retain(|path, states| {
                states.join(&right.get(path).cloned().unwrap_or_else(|| Self::unrecorded(&right, path)));

                *states != PlaceStates::HELD
            });

            if joined != *left {
                changed.push((*root, joined));
            }
        }

        let grows = !changed.is_empty();

        self.0.extend(changed);

        grows
    }
}
