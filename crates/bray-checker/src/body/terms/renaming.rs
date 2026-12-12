use bray_bound_tree::StorageProjection;
use bray_ir::{MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::TypeData;

use super::analysis::{BodyValueName, TermAnalysis, TermState, borrowed_path};
use crate::body::dataflow::BodyLocation;
use crate::body::loans::is_behind_reference;
use crate::body::parts::{component, part_of, with_part};
use crate::body::paths::MovePathId;

/// Where the terms say what a place holds.
struct Referent {
    root: MovePathId,
    /// The parts that lead from the root to the value that the place is a part of. Behind a reference, that value is
    /// what the reference reaches.
    whole: Vec<StorageProjection>,
    /// The parts that lead from that value to the place, as far as terms can name them.
    parts: Vec<StorageProjection>,
    /// Whether the root holds the place itself and not a reference to it.
    followed: bool,
}

impl TermAnalysis<'_> {
    /// Renames what other code may have changed at a location.
    pub(super) fn rename_reached(&self, state: &mut TermState, location: BodyLocation) {
        self.rename_borrowed(state, location);

        for storage in &self.reach().exposed {
            self.store(state, location, self.facts.move_paths().root(*storage), None);
        }
    }

    /// Renames what a write behind a reference changes: the place itself where the terms follow the reference, and
    /// otherwise what each borrow reaches that the reference may come from.
    pub(super) fn rename_behind(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) {
        if !self.rename_place(state, location, storage, projections) {
            self.rename_borrowed(state, location);
        }
    }

    /// Renames each place that the loans written through at a location borrow.
    fn rename_borrowed(&self, state: &mut TermState, location: BodyLocation) {
        for loan in self.reach().written(location) {
            let place = self.body.loans.loan(*loan).place();

            self.rename_place(state, location, place.storage(), place.projections());
        }
    }

    /// Gives a place a new name and returns whether nothing else names it. Where terms can't name the place, the whole
    /// storage on the way to it gets the new name.
    fn rename_place(
        &self,
        state: &mut TermState,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> bool {
        let Some(referent) = self.referent(state, storage, projections) else {
            let root = self.facts.move_paths().root(storage);

            // The borrow of a known place keeps its name, because that says nothing about what the place holds.
            if borrowed_path(&self.read(state, root)).is_none() {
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

        let whole = with_part(&self.part(state, root, &referent.whole), &referent.parts, changed);

        self.replace(state, root, &referent.whole, whole);

        referent.followed
    }

    /// Returns where the terms say what a place holds, when they can name it.
    fn referent(&self, state: &TermState, storage: MirStorageId, projections: &[MirProjection]) -> Option<Referent> {
        let paths = self.facts.move_paths();

        let Some(reference) = projections
            .iter()
            .position(|projection| *projection.kind() == MirProjectionKind::Dereference)
        else {
            let (path, _) = paths.leading_to(storage, projections);

            let (root, _, parts) = self.parts(path);

            return Some(Referent { root, whole: Vec::new(), parts, followed: true });
        };

        let (before, behind) = projections.split_at(reference);

        let path = paths.exact(storage, before)?;

        if !matches!(self.constants.type_data(paths.ty(path)), TypeData::Borrow { .. })
            || is_behind_reference(&behind[1..])
        {
            return None;
        }

        let borrowed = borrowed_path(&self.read(state, path));
        let reached = borrowed.unwrap_or(path);

        let (root, named, whole) = self.parts(reached);

        (named == reached).then(|| Referent {
            root,
            whole,
            parts: behind[1..]
                .iter()
                .map_while(|projection| component(projection.kind()))
                .collect(),
            followed: borrowed.is_some(),
        })
    }
}
