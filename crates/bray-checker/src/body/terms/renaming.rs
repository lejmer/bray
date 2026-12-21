use bray_bound_tree::StorageProjection;
use bray_ir::{MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::TypeData;

use super::analysis::{TermAnalysis, TermState};
use super::borrowing::leads_to_borrow;
use super::names::{BodyValueName, borrow_name};
use super::written::WrittenLoan;
use crate::body::dataflow::BodyLocation;
use crate::body::loans::is_behind_reference;
use crate::body::parts::{component, part_of, with_elements, with_part};
use crate::body::paths::MovePathId;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Where the terms say what a place holds.
struct Referent {
    root: MovePathId,
    /// The parts that lead from the root to the value that the place is a part of. Behind a reference, that value is
    /// what the reference reaches.
    whole: Vec<StorageProjection>,
    /// The parts that lead from that value to the place, as far as terms can name them.
    parts: Vec<StorageProjection>,
    /// Whether the place is the root or a part of it, with no reference on the way.
    direct: bool,
    /// Whether that place is a slice. A write to it changes its elements and not what it is.
    slice: bool,
    /// Whether the root holds the place itself and not a reference to it.
    followed: bool,
    /// Whether the parts lead all the way to the place.
    exact: bool,
    /// How many projections come after the last one that terms can name.
    rest: usize,
}

/// What stays the same in a place that other code writes to.
#[derive(Clone, Copy, Default)]
struct Kept<'kept> {
    parts: &'kept [StorageProjection],
    /// The paths to the only parts that change, when the write changes the value in place.
    changed: Option<&'kept [Box<[StorageProjection]>]>,
    /// Whether the value itself stays, so that only what its references reach can change.
    is_settled: bool,
}

/// Returns a term whose parts borrow the same places as those of another one.
fn with_borrows(term: ExecutionCondition, other: &ExecutionCondition) -> ExecutionCondition {
    if borrow_name(other).is_some() {
        return other.clone();
    }

    match other.kind() {
        ExecutionConditionKind::Present(held) if leads_to_borrow(held) => {
            with_borrows(part_of(&term, StorageProjection::NullableValue), held).present()
        }
        ExecutionConditionKind::Constructed(base, parts) => {
            let term = with_borrows(term, base);

            parts
                .iter()
                .filter(|(_, held)| leads_to_borrow(held))
                .fold(term, |term, (part, held)| {
                    with_part(&term, &[*part], with_borrows(part_of(&term, *part), held))
                })
        }
        _ => term,
    }
}

impl TermAnalysis<'_> {
    /// Renames what other code may have changed at a location.
    pub(super) fn rename_reached(&self, state: &mut TermState, location: BodyLocation) {
        self.rename_borrowed(state, location);

        for place in self.reach().exposed(location) {
            if place.projections().is_empty() {
                self.store(state, location, self.facts.move_paths().root(place.storage()), None);
            } else {
                self.rename_place(state, location, place.storage(), place.projections(), None, Kept::default());
            }
        }
    }

    /// Changes what a write behind a reference reaches: the place itself where the terms follow the reference, and
    /// otherwise what each borrow reaches that the reference may come from. `stored` is what the write leaves in the
    /// place, when the body knows it.
    pub(super) fn write_behind(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
        stored: Option<&ExecutionCondition>,
    ) {
        if !self.rename_place(state, location, storage, projections, stored, Kept::default()) {
            self.rename_borrowed(state, location);
        }
    }

    /// Renames each place that the loans written through at a location borrow.
    pub(super) fn rename_borrowed(&self, state: &mut TermState, location: BodyLocation) {
        for written in self.reach().written(location) {
            let WrittenLoan { kept, is_settled, changed, .. } = written;
            let place = written.place(&self.body.loans);

            self.rename_place(
                state,
                location,
                place.storage(),
                place.projections(),
                None,
                Kept {
                    parts: kept.as_deref().unwrap_or_default(),
                    changed: changed.as_deref(),
                    is_settled: *is_settled,
                },
            );
        }
    }

    /// Gives a place what is stored there, or else a new name, and returns whether nothing else names it. Where terms
    /// can't name the place, the whole storage on the way to it gets the new name. What `kept` says stays the same.
    fn rename_place(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
        stored: Option<&ExecutionCondition>,
        kept: Kept<'_>,
    ) -> bool {
        // Terms say nothing about what a raw pointer addresses, so a write there changes none. The trusted code that
        // made a borrow of it established that it doesn't overlap storage that terms name.
        if self.behind_raw_pointer(projections) {
            return true;
        }

        let Some(referent) = self.referent(state, storage, projections) else {
            let paths = self.facts.move_paths();
            let root = paths.root(paths.named(storage, projections).0);

            // The borrow of a known place keeps its name, because that says nothing about what the place holds.
            if borrow_name(&self.read(state, root)).is_none() {
                self.store(state, location, root, None);
            }

            return false;
        };

        let root = referent.root;

        // The changed part is what it would be in a new value of the whole, which tells apart the parts that one
        // location changes. A union keeps its active variant, because a value can't hold a borrow of a whole that it
        // is a part of.
        let changed = referent
            .whole
            .iter()
            .chain(&referent.parts)
            .fold(self.path_value(BodyValueName::Written(location, root), root), |whole, part| {
                part_of(&whole, *part)
            });

        let whole = self.part(state, root, &referent.whole);

        let changed = if referent.exact {
            let old = referent.parts.iter().fold(whole.clone(), |term, part| part_of(&term, *part));

            let changed = match kept.changed {
                Some(paths) => paths.iter().fold(old.clone(), |value, path| {
                    let part = path.iter().fold(changed.clone(), |whole, part| part_of(&whole, *part));

                    with_part(&value, path, part)
                }),
                None => kept
                    .parts
                    .iter()
                    .fold(changed, |changed, part| with_part(&changed, &[*part], part_of(&old, *part))),
            };

            if kept.is_settled {
                with_borrows(changed, &old)
            } else {
                changed
            }
        } else {
            changed
        };

        let changed = if referent.slice {
            with_elements(
                &referent.parts.iter().fold(whole.clone(), |term, part| part_of(&term, *part)),
                changed,
            )
        } else {
            changed
        };

        let stored = stored
            .filter(|_| referent.exact)
            .and_then(|stored| self.contents(state, stored.clone()));

        let whole = with_part(&whole, &referent.parts, stored.unwrap_or(changed));

        if referent.direct {
            self.settle(state, root);
        }

        self.replace(state, root, &referent.whole, whole);

        referent.followed
    }

    /// Returns where the terms say what a place holds, when they can name it.
    fn referent(&self, state: &TermState, storage: MirStorageId, projections: &[MirProjection]) -> Option<Referent> {
        let paths = self.facts.move_paths();

        let (storage, projections) = paths.named(storage, projections);

        let Some(reference) = projections.iter().position(is_dereference) else {
            let (path, tracked) = paths.leading_to(storage, &projections);

            let (root, named, parts) = self.parts(path);

            let depth = parts.len();

            return Some(Referent {
                root,
                whole: Vec::new(),
                parts,
                direct: true,
                slice: false,
                followed: true,
                exact: named == path && tracked == projections.len(),
                rest: projections.len() - depth,
            });
        };

        let (before, behind) = projections.split_at(reference);

        // A place that only a declaration names, such as the field that a call lends, lies inside what the body tracks.
        let (_, tracked) = paths.leading_to(storage, before);

        let path = paths.exact(storage, &before[..tracked])?;

        let holder = before[tracked..]
            .iter()
            .try_fold(self.read(state, path), |holder, projection| {
                component(projection.kind()).map(|part| part_of(&holder, part))
            })?;

        // A raw pointer says nothing about what it addresses.
        if self.behind_raw_pointer(behind) {
            return None;
        }

        let borrowed = match borrow_name(&holder) {
            Some(BodyValueName::Reborrow(operation)) => {
                let place = self.borrowed_place(operation);
                let projections = [place.projections(), &behind[1..]].concat();

                return self.referent(state, place.storage(), &projections);
            }
            Some(BodyValueName::Borrow(borrowed)) => Some(borrowed),
            // Only what the body tracks has a name for what an unknown reference in it reaches.
            _ if tracked < before.len() => return None,
            _ => None,
        };

        let reached = borrowed.unwrap_or(path);

        let (root, named, whole) = self.parts(reached);

        // The term of a reference stands for what it reaches, so the parts behind another reference follow on.
        let reachable = behind
            .iter()
            .take_while(|projection| is_dereference(projection) || component(projection.kind()).is_some())
            .collect::<Vec<_>>();

        let parts = reachable.iter().filter_map(|projection| component(projection.kind())).collect();
        let last = reachable.last().expect("the part behind a reference starts with the reference");

        let slice = matches!(self.constants.type_data(last.result_type()), TypeData::Slice(_));

        let exact = !slice && reachable.len() == behind.len();

        (named == reached).then_some(Referent {
            root,
            whole,
            parts,
            direct: false,
            slice,
            followed: borrowed.is_some() && !is_behind_reference(&behind[1..]),
            exact,
            rest: behind.len() - reachable.len(),
        })
    }

    /// Whether projections go through a raw pointer.
    pub(super) fn behind_raw_pointer(&self, projections: &[MirProjection]) -> bool {
        projections.iter().any(|projection| {
            is_dereference(projection)
                && !matches!(self.constants.type_data(projection.source_type()), TypeData::Borrow { .. })
        })
    }

    /// Returns how many of the projections of a place terms follow when something writes there. `storage` and
    /// `projections` name the place without lowering's pointers.
    pub(super) fn followed(&self, state: &TermState, storage: MirStorageId, projections: &[MirProjection]) -> usize {
        self.referent(state, storage, projections)
            .map_or(0, |referent| projections.len() - referent.rest)
    }
}

fn is_dereference(projection: &MirProjection) -> bool {
    *projection.kind() == MirProjectionKind::Dereference
}
