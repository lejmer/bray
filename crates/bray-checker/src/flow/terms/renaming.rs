use bray_bound_tree::StorageProjection;
use bray_ir::{MirOperation, MirPlace, MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::{TypeData, TypeId};
use num_bigint::BigInt;

use super::analysis::{Reading, TermAnalysis, TermState};
use super::borrowing::leads_to_borrow;
use super::names::{BodyValueName, borrow_name, slot};
use super::supports::ChangedPlace;
use super::written::WrittenLoan;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::integer;
use crate::flow::loans::{LoanId, LoanOrigin, is_behind_reference, reference_depth};
use crate::flow::parts::component;
use crate::flow::paths::MovePathId;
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
    /// How many references lie on the way from the root to the place.
    references: usize,
    /// Whether the place is the root or a part of it, with no reference on the way.
    direct: bool,
    /// Whether that place is a slice. A write to it changes its elements and not what it is.
    slice: bool,
    /// Whether the root holds the place itself and not a reference to it.
    followed: bool,
    /// Whether the steps lead all the way to the place.
    exact: bool,
    /// The type of what the steps lead to.
    ty: TypeId,
    /// How many projections come after the last one that terms can name.
    rest: usize,
    /// The borrows with a name that lead from the reference to the place.
    borrows: Vec<BodyValueName>,
}

impl Referent {
    fn changed(&self) -> ChangedPlace {
        ChangedPlace {
            root: self.root,
            steps: self
                .whole
                .iter()
                .copied()
                .map(TermStep::Part)
                .chain(self.steps.iter().cloned())
                .collect(),
            references: self.references,
            exact: self.exact,
        }
    }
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

impl Route {
    /// Returns how many of the last projections of a place may have indices that changed since they chose the place.
    pub(super) const fn outdated(self) -> usize {
        match self {
            Self::Direct => 0,
            Self::Borrowed => usize::MAX,
        }
    }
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
        self.rename_borrowed(state, location, Vec::new());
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
                let written = Written::default();

                self.rename_place(state, location, place.storage(), place.projections(), written, &mut Vec::new());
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
        let mut followed = Vec::new();

        if !self.rename_place(state, location, storage, projections, written, &mut followed) {
            self.rename_borrowed(state, location, followed);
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
            .referent(state, storage, projections, 0)
            .is_some_and(|referent| referent.exact);

        if is_named {
            let written = Written { stored, route: Route::Direct, ..Written::default() };

            self.rename_place(state, location, storage, projections, written, &mut Vec::new());
        }

        is_named
    }

    /// Renames each place that the loans written through at a location borrow. A condition can call only `const` functions,
    /// and those can't read atomic or guarded storage, so a write through a shared borrow changes no contents that terms
    /// name. It can still end what a trusted requirement says about their owner.
    ///
    /// The `followed` borrows led to places that already have what the write leaves there, and nothing else in the places
    /// of these borrows changes. The same goes for a borrow of a value that the code only gets something inside of.
    pub(super) fn rename_borrowed(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        mut followed: Vec<BodyValueName>,
    ) {
        let known = followed.len();

        let (around, given): (Vec<_>, Vec<_>) = self.reach().written(location).iter().partition(|loan| loan.is_inside);

        for written in given.into_iter().chain(around) {
            let WrittenLoan {
                loan,
                kept,
                is_settled,
                is_shared,
                is_inside,
                changed,
                route,
                ..
            } = written;

            if *is_shared && self.reading == Reading::Contents {
                continue;
            }

            let known = if *is_inside {
                followed.len()
            } else {
                known
            };

            if self.is_followed(state, *loan, &followed[..known]) {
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
                &mut followed,
            );
        }
    }

    /// Whether a loan is of one of the `followed` borrows, or of a place around the place of one.
    fn is_followed(&self, state: &TermState, loan: LoanId, followed: &[BodyValueName]) -> bool {
        let paths = self.facts.move_paths();
        let loan = self.body.loans.loan(loan);

        let operation = match loan.origin() {
            LoanOrigin::Borrow(operation) => operation,
            LoanOrigin::Lent(_) => {
                return followed.contains(&BodyValueName::MovedInput(paths.root(loan.place().storage())));
            }
            _ => return false,
        };

        let result = self.unit.operation(operation).and_then(MirOperation::result);
        let name = result.and_then(|result| borrow_name(state.values[slot(result.slot())].as_ref()?));

        followed.iter().any(|followed| match (*followed, name) {
            (BodyValueName::Borrow(path), Some(BodyValueName::Borrow(around))) => {
                std::iter::successors(Some(path), |path| paths.parent(*path)).any(|path| path == around)
            }
            (followed, _) => followed == BodyValueName::Reborrow(operation),
        })
    }

    /// Gives a place what a write leaves there, or else a new name. Where terms can't name the place, the whole storage
    /// on the way to it gets the new name. Adds the borrows of the body that terms followed there to `followed`, and
    /// returns whether nothing else names the place.
    fn rename_place(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
        written: Written<'_>,
        followed: &mut Vec<BodyValueName>,
    ) -> bool {
        // Terms say nothing about what a raw pointer addresses, so a write there changes none. The trusted code that
        // made a borrow of it established that it doesn't overlap storage that terms name.
        if self.behind_raw_pointer(projections) {
            return true;
        }

        let Some(referent) = self.referent(state, storage, projections, written.route.outdated()) else {
            let paths = self.facts.move_paths();
            let root = paths.root(paths.named(storage, projections).0);

            self.settle_behind(state, None);

            // The borrow of a known place keeps its name, because that says nothing about what the place holds.
            if borrow_name(&self.read(state, root)).is_none() {
                self.store(state, location, root, None);
            }

            return false;
        };

        let root = referent.root;
        let place = referent.changed();

        followed.extend(&referent.borrows);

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
            .map(|stored| self.settled(state, stored.clone(), root))
            .and_then(|stored| self.contents(self.settled_behind(state, stored, Some(&place))));

        let held = self.placed(referent.ty, &old, stored.unwrap_or(changed));
        let whole = with_step(&whole, &referent.steps, held);

        // An index changes also through a borrow of it. What holds no reference leads to a place only as an index.
        if referent.direct || !self.body.loans.carries_references(self.facts.move_paths().ty(root)) {
            self.settle(state, root);
        }

        self.settle_behind(state, Some(&place));
        self.replace(state, root, &referent.whole, whole);

        referent.followed
    }

    /// Returns what of the body changes with a place, when terms can name it.
    pub(super) fn changed_place(
        &self,
        state: &TermState,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> Option<ChangedPlace> {
        self.referent(state, storage, projections, 0).map(|referent| referent.changed())
    }

    /// Returns where the terms say what a place holds, when they can name it. The indices in the last `outdated`
    /// projections may have changed since they chose the place.
    fn referent(
        &self,
        state: &TermState,
        storage: MirStorageId,
        projections: &[MirProjection],
        outdated: usize,
    ) -> Option<Referent> {
        let paths = self.facts.move_paths();

        let (storage, projections) = paths.named(storage, projections);

        let Some(reference) = projections.iter().position(is_dereference) else {
            let (steps, reached) = self.steps(state, &projections, outdated);

            let rest = projections.len() - reached;

            return Some(Referent {
                root: paths.root(storage),
                whole: Vec::new(),
                steps,
                references: 0,
                direct: true,
                slice: false,
                followed: true,
                exact: rest == 0,
                ty: projections[..reached]
                    .last()
                    .map_or_else(|| paths.ty(paths.root(storage)), MirProjection::result_type),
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

        let name = borrow_name(&holder);

        // Each reference on the way can hold a borrow of its own.
        if let Some(name) = name
            && (!matches!(name, BodyValueName::Borrow(_)) || is_behind_reference(&behind[1..]))
        {
            // Terms forget the name of a borrow when an index on the way to its place changes.
            let outdated = outdated.min(behind.len() - 1);

            let through = |place: &MirPlace| {
                let projections = [place.projections(), &behind[1..]].concat();

                self.referent(state, place.storage(), &projections, outdated)
            };

            let referent = match name {
                BodyValueName::Borrow(path) => through(&paths.place(self.unit.unit(), path)),
                BodyValueName::Reborrow(operation) => through(self.borrowed_place(operation)),
                BodyValueName::MovedInput(input) => {
                    self.referent(state, paths.place(self.unit.unit(), input).storage(), behind, outdated)
                }
                _ => unreachable!("only a borrow names a place"),
            };

            if let Some(mut referent) = referent {
                referent.direct = false;
                referent.rest = referent.rest.min(behind.len() - 1);
                referent.borrows.push(name);

                return Some(referent);
            }
        }

        let borrowed = match name {
            Some(BodyValueName::Borrow(borrowed)) => Some(borrowed),
            Some(_) => return None,
            // Only what the body tracks has a name for what an unknown reference in it reaches.
            _ if tracked < before.len() => return None,
            _ => None,
        };

        let reached = borrowed.unwrap_or(path);

        let (root, named, whole) = self.parts(reached);

        let (steps, count) = self.steps(state, behind, outdated);

        let last = behind[..count]
            .last()
            .expect("the part behind a reference starts with the reference");

        let slice = matches!(self.constants.type_data(last.result_type()), TypeData::Slice(_));

        (named == reached).then_some(Referent {
            root,
            whole,
            steps,
            // The borrow itself leads to the place that it names.
            references: reference_depth(behind) - usize::from(borrowed.is_some()),
            direct: false,
            slice,
            followed: borrowed.is_some() && !is_behind_reference(&behind[1..]),
            exact: !slice && count == behind.len(),
            ty: last.result_type(),
            rest: behind.len() - count,
            borrows: borrowed.map(BodyValueName::Borrow).into_iter().collect(),
        })
    }

    /// Returns the steps that projections take from a value to a part of it, as far as terms can name them, and how many
    /// of the projections they cover. The indices in the last `outdated` projections may have changed since they chose the
    /// part.
    pub(super) fn steps(
        &self,
        state: &TermState,
        projections: &[MirProjection],
        outdated: usize,
    ) -> (Vec<TermStep>, usize) {
        let mut steps = Vec::new();
        let mut covered = 0;

        // Where the slices on the way to the next element start.
        let mut offset = None;

        for (position, projection) in projections.iter().enumerate() {
            let is_current = position < projections.len().saturating_sub(outdated);

            match projection.kind() {
                // The term of a reference stands for what it reaches, so the parts behind it follow on. An element at an
                // index can hold a reference whose borrow the terms don't follow.
                MirProjectionKind::Dereference if !steps.iter().any(|step| matches!(step, TermStep::Element(_))) => {}
                MirProjectionKind::Slice { start, .. } if is_current => {
                    if let Some(start) = start {
                        let ty = self.unit.operand_type(start).expect("an operand belongs to its body");

                        offset = Some((from_offset(offset, self.index(state, start)), ty));
                    }

                    // A write to the slice itself can change each element of the sequence.
                    continue;
                }
                MirProjectionKind::Index(index) if is_current => {
                    match element(from_offset(offset.take(), self.index(state, index))) {
                        Some(step) => steps.push(step),
                        None => break,
                    }
                }
                MirProjectionKind::ElementFromStart(position) if let Some((_, ty)) = offset => {
                    let position = integer(ty, BigInt::from(*position));

                    match element(from_offset(offset.take(), position)) {
                        Some(step) => steps.push(step),
                        None => break,
                    }
                }
                kind => match component(kind) {
                    Some(part) if offset.is_none() => steps.push(TermStep::Part(part)),
                    _ => break,
                },
            }

            covered = position + 1;
        }

        (steps, covered)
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
        self.referent(state, storage, projections, route.outdated())
            .map_or(0, |referent| projections.len() - referent.rest)
    }
}

pub(super) fn is_dereference(projection: &MirProjection) -> bool {
    *projection.kind() == MirProjectionKind::Dereference
}

/// Returns what a position that counts from an offset with a type is in the whole sequence.
fn from_offset(offset: Option<(ExecutionCondition, TypeId)>, position: ExecutionCondition) -> ExecutionCondition {
    match offset {
        Some((offset, _)) => offset.plus(position),
        None => position,
    }
}

/// Returns the step to the element at an index, when the index has a name.
fn element(index: ExecutionCondition) -> Option<TermStep> {
    match index.constant_position() {
        Some(position) => Some(TermStep::Part(position)),
        None => (!index.contains_unknown()).then_some(TermStep::Element(index)),
    }
}
