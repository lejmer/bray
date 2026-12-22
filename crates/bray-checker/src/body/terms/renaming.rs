use bray_bound_tree::StorageProjection;
use bray_ir::{MirOperationId, MirPlace, MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::TypeData;

use super::analysis::{Reading, TermAnalysis, TermState};
use super::borrowing::leads_to_borrow;
use super::names::{BodyValueName, borrow_name};
use super::written::WrittenLoan;
use crate::body::dataflow::BodyLocation;
use crate::body::loans::{LoanOrigin, is_behind_reference};
use crate::body::parts::component;
use crate::body::paths::MovePathId;
use crate::execution_guarantees::parts::{TermStep, part_of, with_elements, with_part, with_step};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Where the terms say what a place holds.
struct Referent {
    root: MovePathId,
    /// The parts that lead from the root to the value that the place is a part of. Behind a reference, that value is
    /// what the reference reaches.
    whole: Vec<StorageProjection>,
    /// The steps that lead from that value to the place, as far as terms can name them.
    steps: Vec<TermStep>,
    /// Whether the place is the root or a part of it, with no reference on the way.
    direct: bool,
    /// Whether that place is a slice. A write to it changes its elements and not what it is.
    slice: bool,
    /// Whether the root holds the place itself and not a reference to it.
    followed: bool,
    /// Whether the steps lead all the way to the place.
    exact: bool,
    /// How many projections come after the last one that terms can name.
    rest: usize,
    /// The borrow operations of the body that lead from the reference to the root.
    borrows: Vec<MirOperationId>,
}

/// What a write leaves in a place.
#[derive(Clone, Copy, Default)]
struct Written<'write> {
    /// The new value, when the body knows it.
    stored: Option<&'write ExecutionCondition>,
    /// The parts that stay the same.
    kept: &'write [StorageProjection],
    /// The paths to the only parts that change, when the write changes the value in place.
    changed: Option<&'write [Box<[StorageProjection]>]>,
    /// Whether the value itself stays, so that only what its references reach can change.
    is_settled: bool,
    route: Route,
}

/// How a write gets to its place.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Route {
    /// The write itself goes to the place, or a borrow does that the body made with the values that the indices on the
    /// way still have at the write.
    Direct,
    /// Through a borrow for which that isn't known. The body may have calculated an index on the way in an earlier round
    /// of a loop, so the terms can't tell which element the borrow reaches.
    #[default]
    Borrowed,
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
        self.rename_borrowed(state, location, &[]);
        self.rename_places(state, location, self.reach().exposed(location));
    }

    /// Gives places that a location may change without naming them new names.
    pub(super) fn rename_places<'place>(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        places: impl Iterator<Item = &'place MirPlace>,
    ) {
        for place in places {
            if place.projections().is_empty() {
                self.store(state, location, self.facts.move_paths().root(place.storage()), None);
            } else {
                self.rename_place(state, location, place.storage(), place.projections(), Written::default());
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
        let written = Written { stored, route: Route::Direct, ..Written::default() };

        if let Some(followed) = self.rename_place(state, location, storage, projections, written) {
            self.rename_borrowed(state, location, &followed);
        }
    }

    /// Gives the element at a run-time index of an array of the body, or a part of the element, what a write stores there
    /// or else a new name. Returns `false` when terms can't name the place.
    pub(super) fn write_element(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
        stored: Option<&ExecutionCondition>,
    ) -> bool {
        let is_named = self
            .referent(state, storage, projections, Route::Direct)
            .is_some_and(|referent| referent.exact);

        if is_named {
            let written = Written { stored, route: Route::Direct, ..Written::default() };

            self.rename_place(state, location, storage, projections, written);
        }

        is_named
    }

    /// Renames each place that the loans written through at a location borrow. A condition can call only `const` functions,
    /// and those can't read atomic or guarded storage, so a write through a shared borrow changes no contents that terms
    /// name. It can still end what a trusted requirement says about their owner.
    ///
    /// The places of the `followed` borrows already have what the write leaves there.
    pub(super) fn rename_borrowed(&self, state: &mut TermState, location: BodyLocation, followed: &[MirOperationId]) {
        for written in self.reach().written(location) {
            let WrittenLoan { kept, is_settled, is_shared, changed, route, .. } = written;

            if *is_shared && self.reading == Reading::Contents {
                continue;
            }

            let origin = self.body.loans.loan(written.loan).origin();

            if matches!(origin, LoanOrigin::Borrow(borrow) if followed.contains(&borrow)) {
                continue;
            }

            let place = written.place(&self.body.loans);

            self.rename_place(
                state,
                location,
                place.storage(),
                place.projections(),
                Written {
                    kept: kept.as_deref().unwrap_or_default(),
                    changed: changed.as_deref(),
                    is_settled: *is_settled,
                    route: *route,
                    ..Written::default()
                },
            );
        }
    }

    /// Gives a place what a write leaves there, or else a new name. Where terms can't name the place, the whole storage
    /// on the way to it gets the new name.
    ///
    /// Returns `None` when nothing else names the place, and otherwise the borrows of the body that terms followed there.
    fn rename_place(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
        written: Written<'_>,
    ) -> Option<Vec<MirOperationId>> {
        // Terms say nothing about what a raw pointer addresses, so a write there changes none. The trusted code that
        // made a borrow of it established that it doesn't overlap storage that terms name.
        if self.behind_raw_pointer(projections) {
            return None;
        }

        let Some(referent) = self.referent(state, storage, projections, written.route) else {
            let paths = self.facts.move_paths();
            let root = paths.root(paths.named(storage, projections).0);

            // The borrow of a known place keeps its name, because that says nothing about what the place holds.
            if borrow_name(&self.read(state, root)).is_none() {
                self.store(state, location, root, None);
            }

            return Some(Vec::new());
        };

        let root = referent.root;

        // The changed part is what it would be in a new value of the whole, which tells apart the parts that one
        // location changes. A union keeps its active variant, because a value can't hold a borrow of a whole that it
        // is a part of.
        let changed = referent
            .whole
            .iter()
            .fold(self.path_value(BodyValueName::Written(location, root), root), |whole, part| {
                part_of(&whole, *part)
            });

        let whole = self.part(state, root, &referent.whole);
        let lead = |term: ExecutionCondition| referent.steps.iter().fold(term, |term, step| step.of(&term));

        let changed = lead(changed);
        let old = lead(whole.clone());

        let changed = if referent.exact {
            let changed = match written.changed {
                Some(paths) => paths.iter().fold(old.clone(), |value, path| {
                    let part = path.iter().fold(changed.clone(), |whole, part| part_of(&whole, *part));

                    with_part(&value, path, part)
                }),
                None => written
                    .kept
                    .iter()
                    .fold(changed, |changed, part| with_part(&changed, &[*part], part_of(&old, *part))),
            };

            if written.is_settled {
                with_borrows(changed, &old)
            } else {
                changed
            }
        } else {
            changed
        };

        let changed = if referent.slice {
            with_elements(&old, changed)
        } else {
            changed
        };

        let stored = written
            .stored
            .filter(|_| referent.exact)
            .and_then(|stored| self.contents(state, stored.clone()));

        let ty = projections[..projections.len() - referent.rest]
            .last()
            .map_or_else(|| self.facts.move_paths().ty(root), MirProjection::result_type);

        let held = self.placed(ty, &old, stored.unwrap_or(changed));
        let whole = with_step(&whole, &referent.steps, held);

        if referent.direct {
            self.settle(state, root);
        }

        self.replace(state, root, &referent.whole, whole);

        (!referent.followed).then_some(referent.borrows)
    }

    /// Returns where the terms say what a place holds, when they can name it.
    fn referent(
        &self,
        state: &TermState,
        storage: MirStorageId,
        projections: &[MirProjection],
        route: Route,
    ) -> Option<Referent> {
        let paths = self.facts.move_paths();

        let (storage, projections) = paths.named(storage, projections);

        let Some(reference) = projections.iter().position(is_dereference) else {
            let steps = projections
                .iter()
                .map_while(|projection| self.step(state, projection, route))
                .collect::<Vec<_>>();

            let rest = projections.len() - steps.len();

            return Some(Referent {
                root: paths.root(storage),
                whole: Vec::new(),
                steps,
                direct: true,
                slice: false,
                followed: true,
                exact: rest == 0,
                rest,
                borrows: Vec::new(),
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

                let mut referent = self.referent(state, place.storage(), &projections, route)?;

                referent.borrows.push(operation);

                return Some(referent);
            }
            Some(BodyValueName::Borrow(borrowed)) => Some(borrowed),
            // Only what the body tracks has a name for what an unknown reference in it reaches.
            _ if tracked < before.len() => return None,
            _ => None,
        };

        let reached = borrowed.unwrap_or(path);

        let (root, named, whole) = self.parts(reached);

        // The term of a reference stands for what it reaches, so the parts behind another reference follow on.
        let mut steps = Vec::new();
        let mut reachable = Vec::new();

        for projection in behind {
            if let Some(step) = self.step(state, projection, route) {
                steps.push(step);
            } else if !is_dereference(projection) || steps.iter().any(|step| matches!(step, TermStep::Element(_))) {
                // An element at an index can hold a reference whose borrow the terms don't follow.
                break;
            }

            reachable.push(projection);
        }

        let last = reachable.last().expect("the part behind a reference starts with the reference");

        let slice = matches!(self.constants.type_data(last.result_type()), TypeData::Slice(_));

        let exact = !slice && reachable.len() == behind.len();

        (named == reached).then_some(Referent {
            root,
            whole,
            steps,
            direct: false,
            slice,
            followed: borrowed.is_some() && !is_behind_reference(&behind[1..]),
            exact,
            rest: behind.len() - reachable.len(),
            borrows: Vec::new(),
        })
    }

    /// Returns the step that a projection takes from a value to a part of it, when terms can name it.
    pub(super) fn step(&self, state: &TermState, projection: &MirProjection, route: Route) -> Option<TermStep> {
        let MirProjectionKind::Index(index) = projection.kind() else {
            return component(projection.kind()).map(TermStep::Part);
        };

        if route == Route::Borrowed {
            return None;
        }

        let index = self.index(state, index);

        match index.constant_position() {
            Some(position) => Some(TermStep::Part(position)),
            None => (!index.is_unknown()).then_some(TermStep::Element(index)),
        }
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
    pub(super) fn followed(
        &self,
        state: &TermState,
        storage: MirStorageId,
        projections: &[MirProjection],
        route: Route,
    ) -> usize {
        self.referent(state, storage, projections, route)
            .map_or(0, |referent| projections.len() - referent.rest)
    }
}

fn is_dereference(projection: &MirProjection) -> bool {
    *projection.kind() == MirProjectionKind::Dereference
}
