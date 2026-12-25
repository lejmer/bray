use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use bray_bound_tree::{ConversionTarget, StorageProjection};
use bray_ir::{
    MirBlockId, MirOperand, MirOperation, MirOperationKind, MirPlaceEffect, MirProjection, MirStorage, MirStorageId,
    MirStorageKind, MirUnitKey,
};
use bray_symbols::{BorrowKind, PredicateDomain, SymbolKind, TypeData, TypeId};

use super::super::find::BodyPremises;
use super::super::merges::replace;
use super::changed::{ChangedValue, ChangedValues, OtherChanges, Seen, ValueTerms, Where};
use crate::flow::completion::completion_at;
use crate::flow::dataflow::{BodyLocation, solve_backward};
use crate::flow::initialization::{InitializationAnalysis, InitializationState, InitializationStatus};
use crate::flow::liveness::{LivenessAnalysis, LivenessState};
use crate::flow::loans::is_behind_reference;
use crate::flow::parts::step_component;
use crate::flow::terms::{BodyTerms, NamedValue, WrittenPlace};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Finds where the values that a block makes or changes have to satisfy what their types require, as a pass goes through
/// the block. The terms can tell the values apart by what they contain or by their owner.
pub(in crate::flow::known) struct ValuePoints<'find, 'body> {
    premises: &'find BodyPremises<'body>,
    block: MirBlockId,
    /// The storages whose references the block may still use from each location on, once the pass needs to know.
    in_use: Option<HashMap<BodyLocation, HashSet<MirStorageId>>>,
    others: OtherChanges<'find>,
    /// What the last search behind the references of a storage read and found, with and without other changes. Most
    /// locations change few storages, so the next one mostly asks for the same.
    behind: HashMap<(MirStorageId, bool), SearchBehind>,
}

/// A search behind the references of a storage.
struct SearchBehind {
    /// What the storage held.
    held: Seen,
    found: Rc<[ChangedValue]>,
}

/// A value that has to satisfy what its type requires at a location.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::flow::known) struct ValuePoint {
    pub(in crate::flow::known) value: ChangedValue,
    /// Whether the location doesn't concern the value. The body only had its last reference to the value before.
    pub(in crate::flow::known) is_released: bool,
}

impl ValuePoint {
    pub(in crate::flow::known) const fn concerned(value: ChangedValue) -> Self {
        Self { value, is_released: false }
    }
}

impl<'find, 'body> ValuePoints<'find, 'body> {
    pub(in crate::flow::known) fn new(
        premises: &'find BodyPremises<'body>,
        block: MirBlockId,
        others: OtherChanges<'find>,
    ) -> Self {
        Self {
            premises,
            block,
            in_use: None,
            others,
            behind: HashMap::new(),
        }
    }

    /// Continues the pass in another block.
    pub(in crate::flow::known) fn enter(&mut self, block: MirBlockId) {
        self.block = block;
        self.in_use = None;
    }

    /// Returns the values that a location is done with or uses whole, which have to satisfy what their types require
    /// there. A new value satisfies them where it is first used.
    pub(in crate::flow::known) fn at(&mut self, location: BodyLocation, terms: ValueTerms<'_, '_>) -> Vec<ValuePoint> {
        let premises = self.premises;
        let mut found = self.dropped(location, terms);
        let mut used = ChangedValues::new(self.others);

        premises.add_used((self.block, location), terms, &mut used);
        premises.add_lent(location, terms, &mut used);

        found.extend(used.values.into_iter().map(ValuePoint::concerned));

        found
    }

    /// Returns the changed values that the body is done with at a location: what it changed behind a reference that it
    /// doesn't use any more, at its end what it changed in storage that it doesn't own, what a scope that ends there
    /// still holds, and where it completes normally what it left in its own storage without using it again.
    fn dropped(&mut self, location: BodyLocation, terms: ValueTerms<'_, '_>) -> Vec<ValuePoint> {
        let premises = self.premises;
        let is_end = premises.ends_at(location);
        let completes = completion_at(premises.unit, location).is_some();
        let ending = premises.scope_storages_ending(self.block, location);

        let held = (completes || !ending.is_empty()).then(|| premises.whole_values_at(self.block, location));

        let mut dropped = ChangedValues::new(self.others);
        let mut released = Vec::new();

        for ((id, storage), holds_references) in premises.unit.storages_with_ids().zip(premises.hold_references()) {
            // A pointer that lowering makes to reach a place stands for the place, and holds nothing of its own.
            if storage.addresses().is_some() {
                continue;
            }

            let is_whole = held.as_ref().is_some_and(|held| held.contains(&id));

            // The terms of owners know that a storage whose scope ended holds no value, although it stays initialized.
            // The body was done with that value where its scope ended.
            let has_ended =
                || terms.owners.is_some_and(|owners| owners.held_in(id).is_unknown()) && premises.has_inner_scope(id);

            let is_left = is_end && premises.outlives_body(id)
                || is_whole && ending.contains(&id)
                || is_whole && completes && is_own(storage.kind()) && !has_ended();

            if is_left {
                let held = terms.readable(&terms.held_in(id));

                premises.add_changed(&held, storage.ty(), Where::Anywhere, &mut dropped);
            }

            if !holds_references {
                continue;
            }

            let held = terms.held_in(id);

            let readable = |changed: &ChangedValue| {
                // Terms share their parts.
                let seen = terms.readable(&Seen {
                    term: changed.term.clone(),
                    owner: changed.owner.clone(),
                });

                ChangedValue { term: seen.term, owner: seen.owner, ty: changed.ty }
            };

            // Nobody else can look at what an input borrows mutably before the body ends, so what the body does to the
            // memory of such a value matters only then.
            let waits = self.others.may_break().is_some()
                && matches!(
                    premises.constants.type_data(storage.ty()),
                    TypeData::Borrow { kind: BorrowKind::Mutable, .. }
                )
                && premises.kept_inputs().contains(&id);

            let behind = self.behind(id, storage.ty(), &held, !waits);

            if waits && is_end {
                let all = self.behind(id, storage.ty(), &held, true);

                dropped
                    .values
                    .extend(all.iter().filter(|value| !behind.contains(value)).map(readable));
            }

            if behind.is_empty() {
                continue;
            }

            let in_use = self.in_use.get_or_insert_with(|| premises.references_in_use(self.block));

            if in_use[&location].contains(&id) {
                continue;
            }

            // Each block before this one already found what it was done with itself.
            let is_start = premises.block(self.block).operations().first().map_or_else(
                || matches!(location, BodyLocation::Terminator(_)),
                |first| location == BodyLocation::Operation(*first),
            );

            let is_decided = is_start
                && self.block != premises.unit.entry()
                && !premises
                    .facts
                    .predecessors(self.block)
                    .iter()
                    .any(|from| premises.references_in_use(*from)[&BodyLocation::Terminator(*from)].contains(&id));

            if is_decided {
                continue;
            }

            released.extend(
                behind
                    .iter()
                    .map(|value| ValuePoint { value: readable(value), is_released: !is_end }),
            );
        }

        dropped.values.into_iter().map(ValuePoint::concerned).chain(released).collect()
    }

    /// Returns the changed values that the references in a storage lead to.
    fn behind(&mut self, storage: MirStorageId, ty: TypeId, held: &Seen, with_others: bool) -> Rc<[ChangedValue]> {
        let key = (storage, with_others);

        if let Some(last) = self.behind.get(&key)
            && last.held == *held
        {
            return Rc::clone(&last.found);
        }

        let others = if with_others {
            self.others
        } else {
            OtherChanges::None
        };

        // A place that the body moved a value out of holds no references any more.
        let term = held
            .owner
            .as_ref()
            .map_or_else(|| held.term.clone(), |owner| owned_contents(&held.term, owner, others));

        // Terms share their parts.
        let owner = held.owner.clone();
        let mut found = ChangedValues::new(others);

        self.premises
            .add_changed(&Seen { term, owner }, ty, Where::BehindReferences, &mut found);

        let search = SearchBehind { held: held.clone(), found: found.values.into() };

        let found = Rc::clone(&search.found);

        self.behind.insert(key, search);

        found
    }
}

/// Returns what a value contains, as far as its owner tells what the body made or changed. A place that the body moved a
/// value out of holds none, although what it last held is still known, and a value that a name stands for didn't change
/// since the name, although what it contains is known. A name of storage says none of that.
fn owned_contents(
    contents: &ExecutionCondition,
    owner: &ExecutionCondition,
    others: OtherChanges<'_>,
) -> ExecutionCondition {
    use ExecutionConditionKind::{Constructed, Present};

    if others.is_storage() {
        return contents.clone();
    }

    if owner.is_unknown() {
        return ExecutionCondition::unknown();
    }

    match (contents.kind(), owner.kind()) {
        (Constructed(base, parts), Constructed(_, owned)) => {
            let parts = parts
                .iter()
                .map(|(part, held)| {
                    let owner = owned.iter().find(|(owned, _)| owned == part);

                    (
                        *part,
                        owner.map_or_else(|| held.clone(), |(_, owner)| owned_contents(held, owner, others)),
                    )
                })
                .collect();

            ExecutionCondition::new(Constructed(Arc::clone(base), parts))
        }
        (Present(held), Present(owned)) => {
            ExecutionCondition::new(Present(Arc::new(owned_contents(held, owned, others))))
        }
        (Constructed(..) | Present(_), _) => owner.clone(),
        _ => contents.clone(),
    }
}

/// Whether a storage holds a value of the body itself, which ends with the body unless it moves the value on.
const fn is_own(kind: &MirStorageKind) -> bool {
    matches!(
        kind,
        MirStorageKind::Local | MirStorageKind::Temporary | MirStorageKind::Parameter(_)
    )
}

impl BodyPremises<'_> {
    /// Returns whether each storage of the body can hold references, in the order of the storages. Every location of the
    /// body asks about all of them.
    fn hold_references(&self) -> &[bool] {
        self.implied.hold_references.get_or_init(|| {
            self.unit
                .storages_with_ids()
                .map(|(_, storage)| self.terms.carries_references(storage.ty()))
                .collect()
        })
    }

    /// Returns the storages of inputs that hold a reference and that the body never replaces, so that each still holds
    /// the same reference when the body ends.
    pub(in crate::flow::known) fn kept_inputs(&self) -> &HashSet<MirStorageId> {
        self.implied.kept_inputs.get_or_init(|| {
            let mut kept = self
                .unit
                .storages_with_ids()
                .filter(|(_, storage)| {
                    matches!(storage.kind(), MirStorageKind::Parameter(_))
                        && matches!(self.constants.type_data(storage.ty()), TypeData::Borrow { .. })
                })
                .map(|(id, _)| id)
                .collect::<HashSet<_>>();

            let mut remove = |storage, projections: &[MirProjection], effect| {
                if !is_behind_reference(projections)
                    && !matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(BorrowKind::Shared))
                {
                    kept.remove(&storage);
                }
            };

            for operation in self.unit.operations() {
                operation.kind().for_each_place_effect(&mut remove);
            }

            for block in self.unit.blocks() {
                let terminator = block.terminator().kind();

                terminator.for_each_place_effect(&mut remove);
                terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut remove));
            }

            kept
        })
    }

    /// Whether some type in the body requires ordinary conditions of its values that the body may have to prove.
    pub(in crate::flow::known) fn requires_ordinary_of_values(&self) -> bool {
        self.clauses
            .types
            .values()
            .any(|requirement| !requirement.of(PredicateDomain::Value).is_empty())
    }

    /// Whether the type of a value requires conditions of a domain of it.
    pub(in crate::flow::known) fn requires_of(&self, value: &ChangedValue, domain: PredicateDomain) -> bool {
        !self.clauses.types[&value.ty].of(domain).is_empty()
    }

    /// Returns the blocks that an edge out of a block leads to and where other paths meet it.
    pub(in crate::flow::known) fn meeting_targets(&self, block: MirBlockId) -> Vec<MirBlockId> {
        let mut targets = Vec::new();

        self.block(block).terminator().kind().for_each_successor(|target| {
            if self.facts.entry_count(target) > 1 && !targets.contains(&target) {
                targets.push(target);
            }
        });

        targets
    }

    /// Returns the changed values that get a new name at `target`, as they are on the edges from `block`. `named` are the
    /// values that `terms` name there. When `terms` tell owners apart, `contents` says what the values contain.
    pub(in crate::flow::known) fn meeting_values(
        &self,
        terms: &BodyTerms<'_>,
        named: &[NamedValue],
        block: MirBlockId,
        target: MirBlockId,
        contents: Option<&BodyTerms<'_>>,
        others: OtherChanges<'_>,
    ) -> Vec<ChangedValue> {
        let types = self.groups.types();

        let named = named
            .iter()
            .filter_map(|named| Some((&named.term, types.type_of(&named.term)?)))
            .filter(|(_, ty)| !types.scalars.contains_key(ty))
            .collect::<Vec<_>>();

        let mut changed = ChangedValues::new(others);

        if named.is_empty() {
            return changed.values;
        }

        for (_, met) in terms.met_values(target).iter().filter(|(from, _)| *from == block) {
            let names = met.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
            let contained = contents.map(|contents| contents.entered(block, target, &names));

            let incoming = |held: &[(ExecutionCondition, ExecutionCondition)], named| {
                replace(named, &|term| {
                    held.iter().find(|(name, _)| name == term).map(|(_, held)| held.clone())
                })
            };

            for (named, ty) in &named {
                let owner = incoming(met, named);

                let seen = match &contained {
                    Some(contained) => Seen {
                        term: owned_contents(&incoming(contained, named), &owner, others),
                        owner: Some(owner),
                    },
                    None => Seen { term: owner, owner: None },
                };

                self.add_changed(&seen, *ty, Where::Anywhere, &mut changed);
            }
        }

        changed.values
    }

    /// Whether an operation only passes a value on to where the source uses it: it stores a new value in a variable,
    /// which creates the value there, or it moves a value through a temporary that lowering makes or into the storage of
    /// the result, which the return uses.
    fn passes_on(&self, operation: &MirOperation) -> bool {
        let MirOperationKind::Store { destination, value, .. } = operation.kind() else {
            return false;
        };

        let is_new = match value {
            MirOperand::Value(_) => true,
            MirOperand::Move(place) | MirOperand::Copy(place) => self.is_passing(place.storage(), place.projections()),
            _ => false,
        };

        destination.projections().is_empty() && (is_new || self.is_passing(destination.storage(), &[]))
    }

    /// Whether a place only holds a value on its way to where the source uses it: a whole temporary that lowering makes,
    /// or the whole storage of the result.
    fn is_passing(&self, storage: MirStorageId, projections: &[MirProjection]) -> bool {
        projections.is_empty()
            && matches!(
                self.unit.storage(storage).map(MirStorage::kind),
                Some(MirStorageKind::Temporary | MirStorageKind::Return)
            )
    }

    /// Whether an operation makes a value out of its operands, which uses them where it is used itself.
    fn builds_value(operation: &MirOperation) -> bool {
        match operation.kind() {
            MirOperationKind::Construct(_) | MirOperationKind::Aggregate(_) => true,
            MirOperationKind::Convert { conversion, .. } => *conversion.target() == ConversionTarget::NullablePresent,
            _ => false,
        }
    }

    /// Adds the changed values in a value that a location uses. A reference in a value is a borrow that the body just
    /// made: the borrow of the program used what it reaches already, and one that lowering makes to reach a place
    /// doesn't use it.
    fn add_used_operand(&self, operand: &MirOperand, terms: ValueTerms<'_, '_>, used: &mut ChangedValues<'_>) {
        if let MirOperand::Value(value) = operand {
            let ty = self.unit.value(*value).expect("an operand belongs to its body").ty();

            if self.constants.unborrowed_type(ty) == ty {
                self.add_operand(operand, terms, used);
            }
        }
    }

    /// Adds the changed values in a value that the body already read.
    fn add_operand(&self, operand: &MirOperand, terms: ValueTerms<'_, '_>, found: &mut ChangedValues<'_>) {
        if let MirOperand::Value(value) = operand {
            let ty = self.unit.value(*value).expect("an operand belongs to its body").ty();

            self.add_changed(&terms.observed(operand), ty, Where::Anywhere, found);
        }
    }

    /// Adds the changed values that a location uses whole: those that it reads, moves, borrows, passes on or replaces, and
    /// those around a write that terms can't follow, which get a new name.
    fn add_used(
        &self,
        (block, location): (MirBlockId, BodyLocation),
        terms: ValueTerms<'_, '_>,
        used: &mut ChangedValues<'_>,
    ) {
        let add_effect = |storage, projections: &[MirProjection], effect, used: &mut ChangedValues<'_>| {
            if matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Move | MirPlaceEffect::Borrow(_)) {
                self.add_changed_in(&self.place(storage, projections), terms, used);
            }
        };

        match location {
            BodyLocation::Operation(id) => {
                let operation = self.operation(id);

                // The body forgets what these places are a part of, so any later value of theirs has to do.
                for left in self.terms.left_places(id, || self.live_in(block)[&location].clone()) {
                    self.add_around((&left, Some(&left)), 0, terms, used);
                }

                // An assignment ends the value that it replaces.
                operation.kind().for_each_place_effect(|storage, inside, effect| match effect {
                    MirPlaceEffect::Assign if inside.is_empty() => {
                        self.add_changed_in(&self.place(storage, inside), terms, used);
                    }
                    MirPlaceEffect::End if used.others.may_break().is_some() => {
                        let gone = self.moved_parts(block, location, storage, inside);

                        self.add_ended(&self.place(storage, inside), &gone, terms, used);
                    }
                    _ => {}
                });

                if self.passes_on(operation) {
                    return;
                }

                let builds = Self::builds_value(operation);

                if !builds {
                    operation
                        .kind()
                        .for_each_operand(|operand| self.add_used_operand(operand, terms, used));
                }

                // A pointer that lowering makes to reach a place doesn't use what is there.
                if !builds && !self.reaches_place(operation) {
                    operation
                        .kind()
                        .for_each_place_effect(|storage, inside, effect| add_effect(storage, inside, effect, used));
                }
            }
            BodyLocation::Terminator(block) => {
                let terminator = self.block(block).terminator().kind();

                terminator.for_each_input(|operand| self.add_used_operand(operand, terms, used));
                terminator.for_each_place_effect(|storage, inside, effect| add_effect(storage, inside, effect, used));

                terminator.for_each_successor_edge(|successor| {
                    successor
                        .for_each_place_effect(|storage, inside, effect| add_effect(storage, inside, effect, used));

                    // A block that only this edge enters reads an argument as the same value, and uses it there.
                    if self.facts.entry_count(successor.target()) == 1 {
                        return;
                    }

                    for argument in successor.arguments() {
                        argument.for_each_operand(|operand| self.add_used_operand(operand, terms, used));
                    }
                });
            }
        }

        let stored = terms.owners.map(|owners| owners.written_places(location));

        for written in terms.contents.written_places(location) {
            let followed = terms.contents.followed(&written);

            if followed < written.projections.len() {
                let around = self.place(written.storage, &written.projections[..followed]);

                self.add_changed_in(&around, terms, used);

                // What the body stored there has another term by its owner.
                let owned = stored.as_ref().and_then(|stored| {
                    stored
                        .iter()
                        .find(|other| (other.storage, &other.projections) == (written.storage, &written.projections))
                });

                self.add_around((&written, owned), followed, terms, used);
            }
        }
    }

    /// Adds the values around a written place, as they are after the write, which the terms of owners can describe apart.
    /// `from` is the number of projections that lead to the outermost one.
    fn add_around(
        &self,
        (written, owned): (&WrittenPlace, Option<&WrittenPlace>),
        from: usize,
        terms: ValueTerms<'_, '_>,
        found: &mut ChangedValues<'_>,
    ) {
        for before in from..written.projections.len() {
            let around = &written.projections[..before];
            let ty = self.place(written.storage, around).ty();

            // What lies behind a raw pointer is the duty of the trusted code that uses it.
            if self.clauses.types.contains_key(&ty) && !self.follow_pointer(around) {
                let value = ChangedValue {
                    term: terms.contents.with_written(written, before),
                    owner: terms.owners.map(|owners| {
                        owned.map_or_else(ExecutionCondition::unknown, |owned| owners.with_written(owned, before))
                    }),
                    ty,
                };

                found.add(value);
            }
        }
    }

    /// Adds the values that others can change a part of, because the body completes while something that outlives it
    /// still borrows that part.
    fn add_lent(&self, location: BodyLocation, terms: ValueTerms<'_, '_>, lent: &mut ChangedValues<'_>) {
        if let Some(completion) = completion_at(self.unit, location) {
            // Storage behind a raw pointer isn't part of the values that hold the pointer.
            for place in self.terms.lent_places(location, completion.result) {
                if !self.follow_pointer(&place.projections) {
                    self.add_around((&place, Some(&place)), 0, terms, lent);
                }
            }
        }
    }

    /// Whether an operation is a borrow that lowering makes to reach a place, and not one of the program.
    fn reaches_place(&self, operation: &MirOperation) -> bool {
        matches!(operation.kind(), MirOperationKind::Borrow { .. })
            && operation
                .result()
                .is_some_and(|result| self.terms.loans().created_by(result).is_none())
    }

    /// Returns the storages of the body that hold a whole value before a location of a block.
    fn whole_values_at(&self, block: MirBlockId, location: BodyLocation) -> HashSet<MirStorageId> {
        let paths = self.facts.move_paths();
        let mut held = HashSet::new();

        self.visit_initialized(block, location, |state| {
            for (id, _) in self.unit.storages_with_ids() {
                let is_whole = paths
                    .holding(id, &[])
                    .is_some_and(|path| state.status(paths, path) == InitializationStatus::Initialized);

                if is_whole {
                    held.insert(id);
                }
            }
        });

        held
    }

    /// Returns the parts of the value in a place that certainly hold none before a location of a block, as the steps that
    /// lead to each of them. No steps at all mean that the whole value is gone.
    fn moved_parts(
        &self,
        block: MirBlockId,
        location: BodyLocation,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> Vec<Vec<StorageProjection>> {
        let paths = self.facts.move_paths();

        let Some(whole) = paths.holding(storage, projections) else {
            return Vec::new();
        };

        let mut gone = Vec::new();

        self.visit_initialized(block, location, |state| {
            let mut pending = vec![(whole, Vec::new())];

            while let Some((path, steps)) = pending.pop() {
                if !state.may_hold(paths, path) {
                    gone.push(steps);

                    continue;
                }

                for child in paths.children(path) {
                    if let Some(step) = paths.step(*child).and_then(step_component) {
                        pending.push((*child, [&steps[..], &[step]].concat()));
                    }
                }
            }
        });

        gone
    }

    /// Visits which storage may hold a value before a location of a block.
    fn visit_initialized(
        &self,
        block: MirBlockId,
        location: BodyLocation,
        mut visit: impl FnMut(&InitializationState),
    ) {
        let analysis = InitializationAnalysis::new(self.unit, self.facts);

        self.initialized().replay(&analysis, self.unit, block, |at, state| {
            if at == location {
                visit(state);
            }
        });
    }

    /// Returns the storages whose scope ends at a location of a block: in front of an operation, or after the terminator
    /// on the way out of the block.
    fn scope_storages_ending(&self, block: MirBlockId, location: BodyLocation) -> Vec<MirStorageId> {
        let ends = self.unit.scope_ends(block);

        if ends.is_empty() {
            return Vec::new();
        }

        let operations = self.block(block).operations();

        let position = match location {
            BodyLocation::Operation(operation) => operations
                .iter()
                .position(|id| *id == operation)
                .expect("an operation lies in its block"),
            BodyLocation::Terminator(_) => operations.len(),
        };

        ends.iter()
            .filter(|end| end.position() == position)
            .flat_map(|end| end.storages().iter().copied())
            .collect()
    }

    /// Whether a storage belongs to a scope inside the body, which ends before the body does.
    fn has_inner_scope(&self, storage: MirStorageId) -> bool {
        self.unit
            .blocks_with_ids()
            .any(|(block, _)| self.unit.scope_ends(block).iter().any(|end| end.storages().contains(&storage)))
    }

    /// Whether the body ends at a location.
    pub(in crate::flow::known) fn ends_at(&self, location: BodyLocation) -> bool {
        let BodyLocation::Terminator(block) = location else {
            return false;
        };

        let mut is_end = true;

        self.block(block).terminator().kind().for_each_successor(|_| is_end = false);

        is_end
    }

    /// Whether the body is the destructor of the value in a storage, which ends with the body.
    pub(super) fn is_destroyed_here(&self, storage: MirStorageId) -> bool {
        let kind = self.unit.storage(storage).expect("a storage belongs to its body").kind();

        matches!(kind, MirStorageKind::BorrowedParameter(_))
            && matches!(self.unit.key(), MirUnitKey::Bound(key) if key.declared_owner().kind() == SymbolKind::Destructor)
    }

    /// Whether others use what a storage holds after the body. A clause only looks at its input.
    fn outlives_body(&self, storage: MirStorageId) -> bool {
        match self.unit.storage(storage).expect("a storage belongs to its body").kind() {
            MirStorageKind::BorrowedParameter(_) => {
                !self.is_destroyed_here(storage)
                    && !matches!(self.unit.key(), MirUnitKey::Bound(key) if key.kind().states_conditions())
            }
            MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_) => true,
            _ => false,
        }
    }

    /// Returns the storages whose references the body may still use from each location of a block on: those that it
    /// reads again, and those that a borrow which it still uses goes through.
    fn references_in_use(&self, block: MirBlockId) -> HashMap<BodyLocation, HashSet<MirStorageId>> {
        self.terms.references_in_use(block, &self.live_in(block))
    }

    /// Returns what the body may still read from each location of a block on.
    fn live_in(&self, block: MirBlockId) -> HashMap<BodyLocation, LivenessState> {
        let end_reads = |_: MirStorageId| true;
        let analysis = LivenessAnalysis::new(self.unit, self.terms.loans(), &end_reads);

        let solved = self
            .implied
            .live
            .get_or_init(|| solve_backward(self.unit, self.facts, &analysis));

        let mut live = HashMap::new();

        solved.replay(&analysis, self.unit, self.facts, block, |location, state| {
            live.insert(location, state.clone());
        });

        live
    }
}
