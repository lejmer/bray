use bray_bound_tree::StorageProjection;
use bray_ir::{MirOperand, MirPlace, MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::{TypeData, TypeId};

use super::super::find::BodyPremises;
use crate::constant::known_array_length;
use crate::execution_guarantees::parts::{ElementChoice, overlay, part_of};
use crate::flow::parts::component;
use crate::flow::terms::{BodyTerms, TermsAt};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A value that the body made or changed itself, whose type requires something of it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::flow::known) struct ChangedValue {
    /// The term of what the value contains.
    pub(in crate::flow::known) term: ExecutionCondition,
    /// The term of the value by its owner, when the search reads those terms too.
    pub(in crate::flow::known) owner: Option<ExecutionCondition>,
    /// The type with the requirements, and not a reference to it.
    pub(in crate::flow::known) ty: TypeId,
}

/// Whether a body may break what the type of a value requires of the memory that the value leads to.
pub(in crate::flow::known) type MayBreak<'find> = &'find dyn Fn(&ExecutionCondition, TypeId) -> bool;

/// What a search counts as a change of a value besides a change of what it contains.
#[derive(Clone, Copy)]
pub(in crate::flow::known) enum OtherChanges<'find> {
    None,
    /// The body may have changed the memory that a value leads to, although it didn't change the value itself.
    Memory(MayBreak<'find>),
    /// A reference in a value leads to other storage, which can contain the same. The terms of owners name storage then.
    Storage,
}

impl<'find> OtherChanges<'find> {
    pub(super) const fn may_break(self) -> Option<MayBreak<'find>> {
        match self {
            Self::Memory(may_break) => Some(may_break),
            Self::None | Self::Storage => None,
        }
    }

    pub(super) const fn is_storage(self) -> bool {
        matches!(self, Self::Storage)
    }
}

/// The changed values that a search found.
pub(in crate::flow::known) struct ChangedValues<'find> {
    pub(super) values: Vec<ChangedValue>,
    pub(super) others: OtherChanges<'find>,
}

impl<'find> ChangedValues<'find> {
    pub(super) const fn new(others: OtherChanges<'find>) -> Self {
        Self { values: Vec::new(), others }
    }

    pub(super) fn add(&mut self, value: ChangedValue) {
        if !self.values.contains(&value) {
            self.values.push(value);
        }
    }
}

/// The terms that a search for changed values reads at a location: those of what values contain, and those of their
/// owners when the search needs both. Both say what the same places and values hold.
#[derive(Clone, Copy)]
pub(in crate::flow::known) struct ValueTerms<'terms, 'body> {
    pub(in crate::flow::known) contents: &'terms TermsAt<'body>,
    pub(in crate::flow::known) owners: Option<&'terms TermsAt<'body>>,
}

/// The terms of one value in both kinds of terms that a search reads.
#[derive(Clone, Eq, PartialEq)]
pub(super) struct Seen {
    pub(super) term: ExecutionCondition,
    pub(super) owner: Option<ExecutionCondition>,
}

impl Seen {
    /// Returns the terms of a part of the value.
    fn part(&self, part: StorageProjection) -> Self {
        Self {
            term: part_of(&self.term, part),
            owner: self.owner.as_ref().map(|owner| part_of(owner, part)),
        }
    }

    /// Returns the terms of the element at an index, when the value is a sequence.
    fn element(&self, index: &ExecutionCondition) -> Self {
        Self {
            term: self.term.clone().element(index.clone()),
            owner: self.owner.as_ref().map(|owner| owner.clone().element(index.clone())),
        }
    }

    /// Returns the terms of each value that the value can be, when it is a part of a sequence that the body changed.
    fn choices(&self) -> Option<Vec<Self>> {
        let choice = ElementChoice::of(&self.term)?;
        let owner = self.owner.as_ref().map(ElementChoice::of);

        let owner_of = |find: &dyn Fn(&ElementChoice) -> Option<ExecutionCondition>| {
            owner
                .as_ref()
                .map(|owner| owner.as_ref().and_then(find).unwrap_or_else(ExecutionCondition::unknown))
        };

        let changed = choice.changed.iter().enumerate().map(|(index, (_, term))| Self {
            term: term.clone(),
            owner: owner_of(&|owner| Some(owner.changed.get(index)?.1.clone())),
        });

        Some(
            changed
                .chain([Self {
                    term: choice.other.clone(),
                    owner: owner_of(&|owner| Some(owner.other.clone())),
                }])
                .collect(),
        )
    }

    /// Returns the terms of the elements of a sequence before the change at an index that isn't a constant, and of the
    /// element that changed.
    fn updated(&self) -> Option<[Self; 2]> {
        let parts = |term: &ExecutionCondition| match term.kind() {
            ExecutionConditionKind::Updated { sequence, element, .. } => {
                Some([sequence.as_ref().clone(), element.as_ref().clone()])
            }
            _ => None,
        };

        let [sequence, element] = parts(&self.term)?;

        let owners = self.owner.as_ref().map(|owner| {
            parts(owner).unwrap_or_else(|| [ExecutionCondition::unknown(), ExecutionCondition::unknown()])
        });

        let [sequence_owner, element_owner] = match owners {
            Some([sequence, element]) => [Some(sequence), Some(element)],
            None => [None, None],
        };

        Some([
            Self { term: sequence, owner: sequence_owner },
            Self { term: element, owner: element_owner },
        ])
    }

    /// Returns the terms of the sequence that the value was before the body changed elements at constant indices, when
    /// the body changed another one before.
    fn updated_before(&self) -> Option<Self> {
        let (term, _) = overlay(&self.term);

        matches!(term.kind(), ExecutionConditionKind::Updated { .. }).then(|| Self {
            term: term.clone(),
            owner: self.owner.as_ref().map(|owner| overlay(owner).0.clone()),
        })
    }

    /// Whether the terms of owners tell that the body changed the value.
    fn is_moved(&self, others: OtherChanges<'_>) -> bool {
        others.is_storage()
            && self.owner.as_ref().is_some_and(|owner| {
                matches!(
                    owner.kind(),
                    ExecutionConditionKind::Constructed(..)
                        | ExecutionConditionKind::Present(_)
                        | ExecutionConditionKind::Updated { .. }
                )
            })
    }

    /// Returns the parts that only the terms of owners tell to be changed, with the terms of each.
    fn moved_parts(&self, others: OtherChanges<'_>) -> Vec<(StorageProjection, Self)> {
        let Some(owner) = self.owner.as_ref().filter(|_| others.is_storage()) else {
            return Vec::new();
        };

        let seen = |part, owner: &ExecutionCondition| {
            let term = part_of(&self.term, part);

            (part, Self { term, owner: Some(owner.clone()) })
        };

        match (owner.kind(), self.term.kind()) {
            (ExecutionConditionKind::Present(_), ExecutionConditionKind::Present(_)) => Vec::new(),
            (ExecutionConditionKind::Present(held), _) => vec![seen(StorageProjection::NullableValue, held)],
            _ => {
                let known = overlay(&self.term).1;

                overlay(owner)
                    .1
                    .iter()
                    .filter(|(part, _)| known.iter().all(|(known, _)| known != part))
                    .map(|(part, held)| seen(*part, held))
                    .collect()
            }
        }
    }

    /// Returns the terms of the value where another term says what the value contains.
    fn with_term(&self, term: &ExecutionCondition, part: StorageProjection) -> Self {
        Self {
            term: term.clone(),
            owner: self.owner.as_ref().map(|owner| part_of(owner, part)),
        }
    }
}

impl<'terms, 'body> ValueTerms<'terms, 'body> {
    /// Returns the terms of what a place holds.
    pub(super) fn place(&self, place: &MirPlace) -> Seen {
        Seen {
            term: self.contents.place(place),
            owner: self.owners.map(|owners| owners.place(place)),
        }
    }

    /// Returns the terms of a value that the body read.
    pub(super) fn observed(&self, operand: &MirOperand) -> Seen {
        Seen {
            term: self.contents.observed(operand),
            owner: self.owners.map(|owners| owners.observed(operand)),
        }
    }

    /// Returns the terms of what a storage holds.
    pub(super) fn held_in(&self, storage: MirStorageId) -> Seen {
        Seen {
            term: self.contents.held_in(storage).clone(),
            owner: self.owners.map(|owners| owners.held_in(storage).clone()),
        }
    }

    /// Returns the terms of a value as others read it.
    pub(super) fn readable(&self, seen: &Seen) -> Seen {
        Seen {
            term: self.contents.readable(&seen.term),
            owner: self
                .owners
                .zip(seen.owner.as_ref())
                .map(|(owners, owner)| owners.readable(owner)),
        }
    }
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
    pub(super) fn add_changed(&self, seen: &Seen, ty: TypeId, place: Where, found: &mut ChangedValues<'_>) {
        if let Some(choices) = seen.choices() {
            for seen in choices {
                self.add_changed(&seen, ty, place, found);
            }

            return;
        }

        let term = &seen.term;
        let reached = self.constants.unborrowed_type(ty);

        let place = if reached == ty {
            place
        } else {
            Where::Anywhere
        };

        self.add_broken(seen, reached, &[], place, &mut Vec::new(), found);

        // A view hides the type of its value, and with it the types of the parts in the term. The body used the value where
        // it made the view, by its own type.
        if matches!(self.constants.type_data(reached), TypeData::TraitView(_)) {
            return;
        }

        let add = |found: &mut ChangedValues<'_>| {
            let changed = ChangedValue {
                term: term.clone(),
                owner: seen.owner.clone(),
                ty: reached,
            };

            if place == Where::Anywhere && self.clauses.types.contains_key(&reached) {
                found.add(changed);
            }
        };

        if let Some([sequence, element]) = seen.updated() {
            self.add_changed(&sequence, reached, place, found);
            self.add_changed(&element, self.element_type(reached), place, found);

            return;
        }

        let moved = seen.moved_parts(found.others);

        match term.kind() {
            ExecutionConditionKind::Constructed(_, parts) => {
                add(found);

                if let Some(before) = seen.updated_before() {
                    self.add_changed(&before, ty, place, found);
                }

                for (part, held) in parts.iter() {
                    self.add_changed_part(&seen.with_term(held, *part), reached, *part, place, found);
                }
            }
            ExecutionConditionKind::Present(held) => {
                let part = StorageProjection::NullableValue;

                self.add_changed_part(&seen.with_term(held, part), reached, part, place, found);
            }
            _ if self.is_own_value(term) || !moved.is_empty() => add(found),
            _ => {}
        }

        for (part, seen) in moved {
            self.add_changed_part(&seen, reached, part, place, found);
        }
    }

    /// Adds the values that end with the value in a place, where the body may break what their types require of the memory
    /// that they lead to. The destructor of a value that the body changed itself is a call of its own. `gone` names the
    /// parts of the value that the body moved out before. Where a destructor completes, only the parts of its own value are
    /// left to end.
    pub(super) fn add_ended(
        &self,
        place: &MirPlace,
        gone: &[Vec<StorageProjection>],
        terms: ValueTerms<'_, '_>,
        found: &mut ChangedValues<'_>,
    ) {
        let seen = terms.place(place);
        let has_run = place.projections().is_empty() && self.is_destroyed_here(place.storage());

        for seen in seen.choices().unwrap_or_else(|| vec![seen]) {
            if has_run {
                self.add_broken_parts(&seen, place.ty(), gone, Where::Anywhere, &mut Vec::new(), found);
            } else {
                self.add_broken(&seen, place.ty(), gone, Where::Anywhere, &mut Vec::new(), found);
            }
        }
    }

    /// Adds a value of a type and the values in it that the body has a name for, where the body may break what their
    /// types require of the memory that they lead to. A value that misses a part isn't whole any more, so only its other
    /// parts count.
    fn add_broken(
        &self,
        seen: &Seen,
        ty: TypeId,
        gone: &[Vec<StorageProjection>],
        place: Where,
        around: &mut Vec<TypeId>,
        found: &mut ChangedValues<'_>,
    ) {
        let Some(may_break) = found.others.may_break() else {
            return;
        };

        if let Some(choices) = seen.choices() {
            for seen in choices {
                self.add_broken(&seen, ty, gone, place, around, found);
            }

            return;
        }

        // A type that holds itself, such as through an owned indirection, has the same parts again.
        if around.contains(&ty) || gone.iter().any(Vec::is_empty) {
            return;
        }

        if place == Where::Anywhere && gone.is_empty() && may_break(&seen.term, ty) {
            found.add(ChangedValue {
                term: seen.term.clone(),
                owner: seen.owner.clone(),
                ty,
            });
        }

        self.add_broken_parts(seen, ty, gone, place, around, found);
    }

    /// Adds the values in a value that the body has a name for, where the body may break what their types require of the
    /// memory that they lead to.
    fn add_broken_parts(
        &self,
        seen: &Seen,
        ty: TypeId,
        gone: &[Vec<StorageProjection>],
        place: Where,
        around: &mut Vec<TypeId>,
        found: &mut ChangedValues<'_>,
    ) {
        let types = self.groups.types();

        around.push(ty);

        // An array that gave each of its elements away holds none.
        let given = gone
            .iter()
            .filter(|gone| matches!(gone[..], [StorageProjection::ElementFromStart(_)]))
            .count();

        let is_empty = given > 0 && known_array_length(self.constants, ty) == Some(given);

        for (part, part_type) in types.parts_of(ty) {
            if part == StorageProjection::AnyElement && is_empty {
                continue;
            }

            let seen = if part == StorageProjection::AnyElement {
                // Without the function that counts elements, there is no core library and no predicate about raw memory.
                let Some((_, length)) = self.length else {
                    continue;
                };

                seen.element(&BodyTerms::any_index(length.ty))
            } else {
                seen.part(part)
            };

            let place = if types.is_reference(ty, part) {
                Where::Anywhere
            } else {
                place
            };

            let gone = gone
                .iter()
                .filter_map(|gone| gone.split_first().filter(|(first, _)| **first == part))
                .map(|(_, rest)| rest.to_vec())
                .collect::<Vec<_>>();

            self.add_broken(&seen, self.constants.unborrowed_type(part_type), &gone, place, around, found);
        }

        around.pop();
    }

    /// Adds the changed values in the term of a part of a value.
    fn add_changed_part(
        &self,
        seen: &Seen,
        owner: TypeId,
        part: StorageProjection,
        place: Where,
        found: &mut ChangedValues<'_>,
    ) {
        // A part that holds a part of a value with a name keeps what that value held, so it isn't changed. The part can
        // be one that the body doesn't name itself, such as one that a call keeps.
        if matches!(seen.term.kind(), ExecutionConditionKind::Projection(..)) && !seen.is_moved(found.others) {
            return;
        }

        let place = if self.groups.types().is_reference(owner, part) {
            Where::Anywhere
        } else {
            place
        };

        self.add_changed(seen, self.part_type(owner, part), place, found);
    }

    /// Adds the changed values that a place holds.
    pub(super) fn add_changed_in(&self, place: &MirPlace, terms: ValueTerms<'_, '_>, found: &mut ChangedValues<'_>) {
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
        seen: &Seen,
        ty: TypeId,
        projections: &[MirProjection],
        found: &mut ChangedValues<'_>,
    ) {
        let Some((projection, rest)) = projections.split_first() else {
            self.add_changed(seen, ty, Where::Anywhere, found);

            return;
        };

        if let Some(choices) = seen.choices() {
            for seen in choices {
                self.add_changed_behind(&seen, ty, projections, found);
            }

            return;
        }

        let next = projection.result_type();

        match projection.kind() {
            // What a slice leaves out still counts, because no term tells it apart.
            MirProjectionKind::Slice { .. } => self.add_changed_behind(seen, ty, rest, found),
            MirProjectionKind::Index(_) | MirProjectionKind::ElementFromEnd(_) => {
                if let Some([sequence, element]) = seen.updated() {
                    self.add_changed_behind(&sequence, ty, projections, found);
                    self.add_changed_behind(&element, next, rest, found);

                    return;
                }

                if let Some(before) = seen.updated_before() {
                    self.add_changed_behind(&before, ty, projections, found);
                }

                let parts = overlay(&seen.term).1.iter();
                let parts = parts.map(|(part, held)| (*part, seen.with_term(held, *part)));

                for (part, held) in parts.chain(seen.moved_parts(found.others)) {
                    if part == StorageProjection::AnyElement {
                        self.add_changed_behind(&held, ty, projections, found);
                    } else {
                        self.add_changed_behind(&held, next, rest, found);
                    }
                }
            }
            _ if self.follows_borrow(projection) => self.add_changed_behind(seen, next, rest, found),
            kind => {
                // What lies behind a raw pointer is the duty of the trusted code that uses it.
                if let Some(part) = component(kind) {
                    self.add_changed_behind(&seen.part(part), next, rest, found);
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

    /// Returns the type of the elements of an array or a slice.
    fn element_type(&self, sequence: TypeId) -> TypeId {
        match self.constants.type_data(sequence) {
            TypeData::Array { element, .. } | TypeData::Slice(element) => *element,
            other => panic!("the body changes an element of {other:?}"),
        }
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
