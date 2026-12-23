use hashbrown::{HashMap, HashSet};

use bray_ir::{
    MirOperand, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId,
    MirStorageKind, MirUnit,
};
use bray_symbols::BorrowKind;

use super::dense::{DenseIndex, DenseSet};
use super::paths::{MovePathId, MovePaths, PathStep};

/// Identifies one place that a body takes a value out of.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct LossId(u32);

impl DenseIndex for LossId {
    fn index(self) -> usize {
        usize::try_from(self.0).expect("loss ids fit in usize")
    }

    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("a body has fewer than u32::MAX places without a value"))
    }
}

/// The places that a body takes values out of, for each storage that loses elements of an array.
///
/// A move path stands for any element, so it can't tell whether a write gives back the element that is gone. These places
/// keep the index. Lowering copies an index for each use, so two copies of one variable select the same element for as
/// long as the variable keeps its value.
#[derive(Clone, Debug)]
pub(super) struct Losses {
    places: Vec<Box<[MirProjection]>>,
    ids: HashMap<MirStorageId, HashMap<Box<[MirProjection]>, LossId>>,
    /// The place that each index was copied from, or the index itself.
    sources: HashMap<MirStorageId, MirPlace>,
}

/// The places that may be without a value at one point of a body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LossState {
    maybe_lost: DenseSet<LossId>,
    /// The lost places with an index whose source may have another value than when the place lost its own.
    maybe_elsewhere: DenseSet<LossId>,
    /// The indexes, by the path of their storage, whose source may have another value than when they were copied.
    maybe_outdated: DenseSet<MovePathId>,
}

impl Losses {
    pub(super) fn new(unit: &MirUnit, paths: &MovePaths) -> Self {
        let mut losing = HashSet::new();

        for_each_effect(unit, |storage, projections, effect| {
            let (storage, projections) = paths.named(storage, projections);

            if takes(effect) && steps(&projections).is_some_and(|steps| steps.iter().any(PathStep::is_element)) {
                losing.insert(storage);
            }
        });

        let mut losses = Self {
            places: Vec::new(),
            ids: HashMap::new(),
            sources: HashMap::new(),
        };

        if losing.is_empty() {
            return losses;
        }

        // The whole storage has no value before its first write.
        for storage in &losing {
            losses.add(*storage, &[]);
        }

        for_each_effect(unit, |storage, projections, effect| {
            let (storage, projections) = paths.named(storage, projections);

            if losing.contains(&storage) && takes(effect) && steps(&projections).is_some() {
                losses.add(storage, &projections);
            }
        });

        losses.sources = index_sources(unit, paths, &losing);

        losses
    }

    fn add(&mut self, storage: MirStorageId, projections: &[MirProjection]) {
        let ids = self.ids.entry(storage).or_default();

        if !ids.contains_key(projections) {
            ids.insert(projections.into(), LossId::from_index(self.places.len()));
            self.places.push(projections.into());
        }
    }

    /// Returns whether a written place holds a lost one, for indexes whose sources kept their values.
    fn holds(&self, written: &[MirProjection], lost: &[MirProjection]) -> bool {
        let source = |operand| index_storage(operand).and_then(|index| self.sources.get(&index));

        written.len() <= lost.len()
            && written
                .iter()
                .zip(lost)
                .all(|(written, lost)| match (written.kind(), lost.kind()) {
                    (MirProjectionKind::Index(written), MirProjectionKind::Index(lost)) => {
                        source(written).is_some_and(|written| source(lost) == Some(written))
                    }
                    (written, lost) => written == lost,
                })
    }
}

impl LossState {
    pub(super) fn unreached(losses: &Losses, paths: &MovePaths) -> Self {
        Self {
            maybe_lost: DenseSet::empty(losses.places.len()),
            maybe_elsewhere: DenseSet::empty(losses.places.len()),
            maybe_outdated: DenseSet::empty(if losses.sources.is_empty() {
                0
            } else {
                paths.len()
            }),
        }
    }

    /// Records that a place has no value.
    pub(super) fn lose(
        &mut self,
        losses: &Losses,
        paths: &MovePaths,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) {
        let Some(id) = losses.ids.get(&storage).and_then(|ids| ids.get(projections)) else {
            return;
        };

        self.maybe_lost.insert(*id);

        if self.is_outdated(losses, paths, projections) {
            self.maybe_elsewhere.insert(*id);
        }
    }

    /// Records that a place has a value again. Returns the outermost value around it that has all of its parts then, as the
    /// number of projections that lead to it.
    pub(super) fn fill(
        &mut self,
        losses: &Losses,
        paths: &MovePaths,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> Option<usize> {
        let ids = losses.ids.get(&storage)?;

        if !self.is_outdated(losses, paths, projections) {
            for (lost, id) in ids {
                if !self.maybe_elsewhere.contains(*id) && losses.holds(projections, lost) {
                    self.maybe_lost.remove(*id);
                }
            }
        }

        (0..=projections.len()).find(|around| {
            ids.iter()
                .all(|(lost, id)| !self.maybe_lost.contains(*id) || !may_overlap(&projections[..*around], lost))
        })
    }

    /// Records that a storage has another value, which can be an index or the source of one.
    pub(super) fn change(&mut self, losses: &Losses, paths: &MovePaths, storage: MirStorageId) {
        for (index, source) in &losses.sources {
            if *index != storage && source.storage() != storage {
                continue;
            }

            self.maybe_outdated.set(paths.root(*index), *index != storage);

            for (id, place) in losses.places.iter().enumerate() {
                let id = LossId::from_index(id);

                if self.maybe_lost.contains(id) && indexes(place).any(|used| used == *index) {
                    self.maybe_elsewhere.insert(id);
                }
            }
        }
    }

    fn is_outdated(&self, losses: &Losses, paths: &MovePaths, projections: &[MirProjection]) -> bool {
        indexes(projections)
            .any(|index| losses.sources.contains_key(&index) && self.maybe_outdated.contains(paths.root(index)))
    }

    pub(super) fn join(&mut self, incoming: &Self) -> bool {
        let lost = self.maybe_lost.union_with(&incoming.maybe_lost);
        let elsewhere = self.maybe_elsewhere.union_with(&incoming.maybe_elsewhere);
        let outdated = self.maybe_outdated.union_with(&incoming.maybe_outdated);

        lost || elsewhere || outdated
    }
}

const fn takes(effect: MirPlaceEffect) -> bool {
    matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::End)
}

/// Returns the storage that holds an index, when nothing else is in it.
fn index_storage(operand: &MirOperand) -> Option<MirStorageId> {
    match operand {
        MirOperand::Copy(place) if place.projections().is_empty() => Some(place.storage()),
        _ => None,
    }
}

/// Returns the storages that hold the indexes on the way to a place.
fn indexes(projections: &[MirProjection]) -> impl Iterator<Item = MirStorageId> + '_ {
    projections.iter().filter_map(|projection| match projection.kind() {
        MirProjectionKind::Index(operand) => index_storage(operand),
        _ => None,
    })
}

/// Returns the steps to a place, or `None` when the place lies behind a dereference or a slice.
fn steps(projections: &[MirProjection]) -> Option<Vec<PathStep>> {
    projections.iter().map(|projection| PathStep::of(projection.kind())).collect()
}

/// Returns whether two places of one storage may share a part.
fn may_overlap(first: &[MirProjection], second: &[MirProjection]) -> bool {
    first.iter().zip(second).all(|(first, second)| {
        first.kind() == second.kind()
            || match (PathStep::of(first.kind()), PathStep::of(second.kind())) {
                (Some(first), Some(second)) => {
                    first.is_element()
                        && second.is_element()
                        && (first == PathStep::Elements || second == PathStep::Elements)
                }
                _ => true,
            }
    })
}

/// Returns the place that each index into the given storages was copied from. An index that isn't a copy, or that gets
/// more than one, stands for itself. So does a copy of a static, which other code can change, and a copy of an element at
/// a run-time index, because that index can change too. An index that something can change through a borrow has no
/// place.
fn index_sources(unit: &MirUnit, paths: &MovePaths, losing: &HashSet<MirStorageId>) -> HashMap<MirStorageId, MirPlace> {
    let mut used = HashSet::new();
    let mut borrowed = HashSet::new();
    let mut writes = HashMap::<_, usize>::new();

    for_each_effect(unit, |storage, projections, effect| {
        let (storage, projections) = paths.named(storage, projections);

        if losing.contains(&storage) {
            used.extend(indexes(&projections));
        }

        match effect {
            MirPlaceEffect::Borrow(BorrowKind::Mutable) => {
                borrowed.insert(storage);
            }
            MirPlaceEffect::Initialize | MirPlaceEffect::Assign => *writes.entry(storage).or_default() += 1,
            _ => {}
        }
    });

    let mut copies = HashMap::new();

    for operation in unit.operations() {
        if let MirOperationKind::Store { destination, value: MirOperand::Copy(value), .. } = operation.kind()
            && destination.projections().is_empty()
            && writes.get(&destination.storage()) == Some(&1)
            && steps(value.projections()).is_some_and(|steps| !steps.contains(&PathStep::Elements))
            && !unit.storage(value.storage()).is_some_and(|source| is_static(source.kind()))
        {
            copies.insert(
                destination.storage(),
                MirPlace::new(value.storage(), value.projections().to_vec(), value.ty()),
            );
        }
    }

    used.into_iter()
        .filter_map(|index| {
            let ty = unit.storage(index).expect("an index is a storage of its body").ty();
            let source = copies.remove(&index).unwrap_or_else(|| MirPlace::new(index, [], ty));

            (!borrowed.contains(&index) && !borrowed.contains(&source.storage())).then_some((index, source))
        })
        .collect()
}

const fn is_static(kind: &MirStorageKind) -> bool {
    matches!(kind, MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
}

fn for_each_effect(unit: &MirUnit, mut visit: impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)) {
    for block in unit.blocks() {
        for operation in block.operations() {
            unit.operation(*operation)
                .expect("a block lists operations of its body")
                .kind()
                .for_each_place_effect(&mut visit);
        }

        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(&mut visit);
        terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }
}
