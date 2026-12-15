use bray_bound_tree::StorageProjection;
use bray_ir::{MirPlace, MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::{TypeData, TypeId};

use super::super::find::BodyPremises;
use crate::body::parts::{component, overlay, part_of};
use crate::body::terms::TermsAt;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A value that the body made or changed itself, whose type requires something of it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct ChangedValue {
    pub(super) term: ExecutionCondition,
    /// The type with the requirements, and not a reference to it.
    pub(super) ty: TypeId,
}

/// Where in a value to look for changed ones.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Where {
    Anywhere,
    /// Only where a reference leads. The term of a borrow of the body leads nowhere, because the borrowed storage says
    /// what it holds.
    BehindReferences,
}

impl BodyPremises<'_> {
    /// Adds the changed values in a term of a type.
    pub(super) fn add_changed(
        &self,
        term: &ExecutionCondition,
        ty: TypeId,
        place: Where,
        found: &mut Vec<ChangedValue>,
    ) {
        let reached = self.constants.unborrowed_type(ty);

        let place = if reached == ty {
            place
        } else {
            Where::Anywhere
        };

        let mut add = || {
            let changed = ChangedValue { term: term.clone(), ty: reached };

            if place == Where::Anywhere && self.clauses.types.contains_key(&reached) && !found.contains(&changed) {
                found.push(changed);
            }
        };

        match term.kind() {
            ExecutionConditionKind::Constructed(_, parts) => {
                add();

                for (part, held) in parts.iter() {
                    self.add_changed_part(held, reached, *part, place, found);
                }
            }
            ExecutionConditionKind::Present(held) => {
                self.add_changed_part(held, reached, StorageProjection::NullableValue, place, found);
            }
            _ if self.is_own_value(term) => add(),
            _ => {}
        }
    }

    /// Adds the changed values in the term of a part of a value.
    fn add_changed_part(
        &self,
        term: &ExecutionCondition,
        owner: TypeId,
        part: StorageProjection,
        place: Where,
        found: &mut Vec<ChangedValue>,
    ) {
        let place = if self.groups.types().is_reference(owner, part) {
            Where::Anywhere
        } else {
            place
        };

        self.add_changed(term, self.part_type(owner, part), place, found);
    }

    /// Adds the changed values that a place holds.
    pub(super) fn add_changed_in(&self, place: &MirPlace, terms: &TermsAt<'_>, found: &mut Vec<ChangedValue>) {
        let (storage, projections) = self.facts.move_paths().named(place.storage(), place.projections());

        // An element at a run-time index can be any of them, so the rest of the way leads through each one.
        let known = projections
            .iter()
            .take_while(|projection| component(projection.kind()).is_some() || self.follows_borrow(projection))
            .count();

        let (known, rest) = projections.split_at(known);

        let place = self.place(storage, known);

        self.add_changed_behind(&terms.place(&place), place.ty(), rest, found);
    }

    /// Adds the changed values that projections lead to from a term of a type.
    fn add_changed_behind(
        &self,
        term: &ExecutionCondition,
        ty: TypeId,
        projections: &[MirProjection],
        found: &mut Vec<ChangedValue>,
    ) {
        let Some((projection, rest)) = projections.split_first() else {
            self.add_changed(term, ty, Where::Anywhere, found);

            return;
        };

        let next = projection.result_type();

        match projection.kind() {
            // What a slice leaves out still counts, because no term tells it apart.
            MirProjectionKind::Slice { .. } => self.add_changed_behind(term, ty, rest, found),
            MirProjectionKind::Index(_) | MirProjectionKind::ElementFromEnd(_) => {
                for (part, held) in overlay(term).1 {
                    if *part == StorageProjection::AnyElement {
                        self.add_changed_behind(held, ty, projections, found);
                    } else {
                        self.add_changed_behind(held, next, rest, found);
                    }
                }
            }
            _ if self.follows_borrow(projection) => self.add_changed_behind(term, next, rest, found),
            kind => {
                // What lies behind a raw pointer is the duty of the trusted code that uses it.
                if let Some(part) = component(kind) {
                    self.add_changed_behind(&part_of(term, part), next, rest, found);
                }
            }
        }
    }

    /// Whether a projection goes through a reference, and not through a raw pointer.
    fn follows_borrow(&self, projection: &MirProjection) -> bool {
        *projection.kind() == MirProjectionKind::Dereference
            && matches!(self.constants.type_data(projection.source_type()), TypeData::Borrow { .. })
    }

    /// Whether projections go through a raw pointer.
    pub(super) fn follow_pointer(&self, projections: &[MirProjection]) -> bool {
        projections
            .iter()
            .any(|projection| *projection.kind() == MirProjectionKind::Dereference && !self.follows_borrow(projection))
    }

    /// Returns the place in a storage that projections lead to.
    pub(super) fn place(&self, storage: MirStorageId, projections: &[MirProjection]) -> MirPlace {
        let ty = projections.last().map_or_else(
            || self.unit.storage(storage).expect("a place is in storage of its body").ty(),
            MirProjection::result_type,
        );

        MirPlace::new(storage, projections.iter().cloned(), ty)
    }

    /// Returns the type of a part that the body wrote to a value. A reference has the type of what it reaches.
    fn part_type(&self, owner: TypeId, part: StorageProjection) -> TypeId {
        // A slice names its elements by a slice that holds them.
        if part == StorageProjection::AnyElement {
            return owner;
        }

        self.groups
            .types()
            .part(owner, part)
            .unwrap_or_else(|| panic!("the body writes {part:?} of {owner:?}, so the type of that part is known"))
    }
}
