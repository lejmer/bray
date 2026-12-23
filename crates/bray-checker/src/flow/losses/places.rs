use hashbrown::{HashMap, HashSet};

use bray_ir::{MirBlockId, MirProjection, MirProjectionKind, MirStorageId, MirUnit};

use super::effects::{for_each_effect, index_storage, indexes, may_overlap, steps, takes};
use super::sources::{IndexSource, index_sources};
use crate::flow::dense::{DenseIndex, DenseSet};
use crate::flow::paths::{MovePathId, MovePaths, PathStep};

/// Identifies one place that a body takes a value out of.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::flow) struct LossId(u32);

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
/// keep the index. Lowering copies an index for each use, so two indexes that were calculated in the same way select the same
/// element for as long as everything that they were calculated from keeps its value.
#[derive(Clone, Debug)]
pub(in crate::flow) struct Losses {
    places: Vec<Box<[MirProjection]>>,
    ids: HashMap<MirStorageId, HashMap<Box<[MirProjection]>, LossId>>,
    /// How each index was calculated.
    sources: HashMap<MirStorageId, IndexSource>,
}

/// The places that may be without a value at one point of a body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::flow) struct LossState {
    maybe_lost: DenseSet<LossId>,
    /// The lost places with an index whose source may have another value than when the place lost its own.
    maybe_elsewhere: DenseSet<LossId>,
    /// The indexes, by the path of their storage, whose source may have another value than when they were copied.
    maybe_outdated: DenseSet<MovePathId>,
}

impl Losses {
    pub(in crate::flow) fn new(unit: &MirUnit, paths: &MovePaths, order: &[(MirBlockId, Option<MirBlockId>)]) -> Self {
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

        losses.sources = index_sources(unit, paths, &losing, order);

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
    pub(in crate::flow) fn unreached(losses: &Losses, paths: &MovePaths) -> Self {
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
    pub(in crate::flow) fn lose(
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
    pub(in crate::flow) fn fill(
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
    pub(in crate::flow) fn change(&mut self, losses: &Losses, paths: &MovePaths, storage: MirStorageId) {
        for (index, source) in &losses.sources {
            if *index != storage && !source.reads(storage) {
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

    pub(in crate::flow) fn join(&mut self, incoming: &Self) -> bool {
        let lost = self.maybe_lost.union_with(&incoming.maybe_lost);
        let elsewhere = self.maybe_elsewhere.union_with(&incoming.maybe_elsewhere);
        let outdated = self.maybe_outdated.union_with(&incoming.maybe_outdated);

        lost || elsewhere || outdated
    }
}
