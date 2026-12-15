use std::collections::{HashMap, HashSet};

use bray_bound_tree::ConversionTarget;
use bray_ir::{
    MirBlockId, MirOperand, MirOperation, MirOperationKind, MirPlaceEffect, MirProjection, MirStorage, MirStorageId,
    MirStorageKind, MirUnitKey,
};
use bray_symbols::{PredicateDomain, SymbolKind};

use super::super::find::BodyPremises;
use super::super::merges::replace;
use super::changed::{ChangedValue, Seen, ValueTerms, Where};
use crate::body::completion::completion_at;
use crate::body::dataflow::{BodyLocation, solve_backward};
use crate::body::liveness::LivenessAnalysis;
use crate::body::terms::{BodyTerms, NamedValue, WrittenPlace};

/// Finds where the values that a block makes or changes have to satisfy what their types require, as a pass goes through
/// the block. The terms can tell the values apart by what they contain or by their owner.
pub(in crate::body::known) struct ValuePoints<'find, 'body> {
    premises: &'find BodyPremises<'body>,
    block: MirBlockId,
    /// The location that the pass visited last.
    last: Option<BodyLocation>,
    /// The storages whose references the block may still use from each location on, once the pass needs to know.
    in_use: Option<HashMap<BodyLocation, HashSet<MirStorageId>>>,
}

impl<'find, 'body> ValuePoints<'find, 'body> {
    pub(in crate::body::known) const fn new(premises: &'find BodyPremises<'body>, block: MirBlockId) -> Self {
        Self { premises, block, last: None, in_use: None }
    }

    /// Returns the values that a location is done with or uses whole, each with the location where they have to satisfy
    /// what their types require. A new value satisfies them where it is first used.
    pub(in crate::body::known) fn at(
        &mut self,
        location: BodyLocation,
        terms: ValueTerms<'_, '_>,
    ) -> [(BodyLocation, Vec<ChangedValue>); 2] {
        let premises = self.premises;
        let last = self.last.replace(location);

        let dropped = self.dropped(location, terms);
        let mut used = Vec::new();

        premises.add_used(location, terms, &mut used);
        premises.add_lent(location, terms, &mut used);

        let before = last.unwrap_or(location);

        [(before, dropped), (location, used)]
    }

    /// Returns the changed values that the body is done with at a location although others use them next: what it changed
    /// behind a reference that it doesn't use any more, and at its end also what it changed in storage that it doesn't
    /// own.
    fn dropped(&mut self, location: BodyLocation, terms: ValueTerms<'_, '_>) -> Vec<ChangedValue> {
        let premises = self.premises;
        let is_end = premises.ends_at(location);
        let mut dropped = Vec::new();

        for (id, storage) in premises.unit.storages_with_ids() {
            if is_end && premises.outlives_body(storage.kind()) {
                let held = terms.readable(&terms.held_in(id));

                premises.add_changed(&held, storage.ty(), Where::Anywhere, &mut dropped);
            }

            let mut behind = Vec::new();

            if premises.terms.carries_borrows(storage.ty()) {
                premises.add_changed(&terms.held_in(id), storage.ty(), Where::BehindReferences, &mut behind);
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

            dropped.extend(behind.into_iter().map(|changed| {
                let seen = terms.readable(&Seen { term: changed.term, owner: changed.owner });

                ChangedValue { term: seen.term, owner: seen.owner, ty: changed.ty }
            }));
        }

        dropped
    }
}

impl BodyPremises<'_> {
    /// Whether some type in the body requires conditions of a domain of its values.
    pub(in crate::body) fn requires_of_values(&self, domain: PredicateDomain) -> bool {
        self.clauses
            .types
            .values()
            .any(|requirement| !requirement.of(domain).is_empty())
    }

    /// Whether the type of a value requires conditions of a domain of it.
    pub(in crate::body::known) fn requires_of(&self, value: &ChangedValue, domain: PredicateDomain) -> bool {
        !self.clauses.types[&value.ty].of(domain).is_empty()
    }

    /// Returns the blocks that an edge out of a block leads to and where other paths meet it.
    pub(in crate::body::known) fn meeting_targets(&self, block: MirBlockId) -> Vec<MirBlockId> {
        let mut targets = Vec::new();

        self.block(block).terminator().kind().for_each_successor(|target| {
            if self.facts.entry_count(target) > 1 && !targets.contains(&target) {
                targets.push(target);
            }
        });

        targets
    }

    /// Returns the changed values that get a new name at `target`, as they are on the edges from `block`. `named` are the
    /// values that `terms` name there.
    pub(in crate::body::known) fn meeting_values(
        &self,
        terms: &BodyTerms<'_>,
        named: &[NamedValue],
        block: MirBlockId,
        target: MirBlockId,
    ) -> Vec<ChangedValue> {
        let types = self.groups.types();

        let named = named
            .iter()
            .filter_map(|named| Some((&named.term, types.type_of(&named.term)?)))
            .filter(|(_, ty)| !types.scalars.contains_key(ty))
            .collect::<Vec<_>>();

        let mut changed = Vec::new();

        if named.is_empty() {
            return changed;
        }

        for (_, met) in terms.met_values(target).iter().filter(|(from, _)| *from == block) {
            for (named, ty) in &named {
                let incoming = replace(named, &|term| {
                    met.iter().find(|(name, _)| name == term).map(|(_, held)| held.clone())
                });

                let seen = Seen { term: incoming, owner: None };

                self.add_changed(&seen, *ty, Where::Anywhere, &mut changed);
            }
        }

        changed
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
    fn add_used_operand(&self, operand: &MirOperand, terms: ValueTerms<'_, '_>, used: &mut Vec<ChangedValue>) {
        if let MirOperand::Value(value) = operand {
            let ty = self.unit.value(*value).expect("an operand belongs to its body").ty();

            if self.constants.unborrowed_type(ty) == ty {
                self.add_operand(operand, terms, used);
            }
        }
    }

    /// Adds the changed values in a value that the body already read.
    fn add_operand(&self, operand: &MirOperand, terms: ValueTerms<'_, '_>, found: &mut Vec<ChangedValue>) {
        if let MirOperand::Value(value) = operand {
            let ty = self.unit.value(*value).expect("an operand belongs to its body").ty();

            self.add_changed(&terms.observed(operand), ty, Where::Anywhere, found);
        }
    }

    /// Adds the changed values that a location uses whole: those that it reads, moves, borrows or passes on, and those
    /// around a write that terms can't follow, which get a new name.
    fn add_used(&self, location: BodyLocation, terms: ValueTerms<'_, '_>, used: &mut Vec<ChangedValue>) {
        let add_effect = |storage, projections: &[MirProjection], effect, used: &mut Vec<_>| {
            if matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Move | MirPlaceEffect::Borrow(_)) {
                self.add_changed_in(&self.place(storage, projections), terms, used);
            }
        };

        match location {
            BodyLocation::Operation(id) => {
                let operation = self.operation(id);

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
                if !self.reaches_place(operation) {
                    operation.kind().for_each_place_effect(|storage, inside, effect| {
                        if !(builds && self.is_passing(storage, inside)) {
                            add_effect(storage, inside, effect, used);
                        }
                    });
                }
            }
            BodyLocation::Terminator(block) => {
                let terminator = self.block(block).terminator().kind();

                terminator.for_each_input(|operand| self.add_used_operand(operand, terms, used));
                terminator.for_each_place_effect(|storage, inside, effect| add_effect(storage, inside, effect, used));

                terminator.for_each_successor_edge(|successor| {
                    successor
                        .for_each_place_effect(|storage, inside, effect| add_effect(storage, inside, effect, used));

                    for argument in successor.arguments() {
                        argument.for_each_operand(|operand| self.add_used_operand(operand, terms, used));
                    }
                });
            }
        }

        for written in terms.contents.written_places(location) {
            let followed = terms.contents.followed(&written);

            if followed < written.projections.len() {
                let around = self.place(written.storage, &written.projections[..followed]);

                self.add_changed_in(&around, terms, used);
                self.add_around(&written, followed, terms, used);
            }
        }
    }

    /// Adds the values around a written place, as they are after the write. `from` is the number of projections that
    /// lead to the outermost one.
    fn add_around(
        &self,
        written: &WrittenPlace,
        from: usize,
        terms: ValueTerms<'_, '_>,
        found: &mut Vec<ChangedValue>,
    ) {
        for before in from..written.projections.len() {
            let around = &written.projections[..before];
            let ty = self.place(written.storage, around).ty();

            // What lies behind a raw pointer is the duty of the trusted code that uses it.
            if self.clauses.types.contains_key(&ty) && !self.follow_pointer(around) {
                let value = ChangedValue {
                    term: terms.contents.with_written(written, before),
                    owner: terms.owners.map(|owners| owners.with_written(written, before)),
                    ty,
                };

                if !found.contains(&value) {
                    found.push(value);
                }
            }
        }
    }

    /// Adds the values that others can change a part of, because the body completes while something that outlives it
    /// still borrows that part.
    fn add_lent(&self, location: BodyLocation, terms: ValueTerms<'_, '_>, lent: &mut Vec<ChangedValue>) {
        if let Some(completion) = completion_at(self.unit, location) {
            for place in self.terms.lent_places(location, completion.result) {
                self.add_around(&place, 0, terms, lent);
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

    /// Whether the body ends at a location.
    fn ends_at(&self, location: BodyLocation) -> bool {
        let BodyLocation::Terminator(block) = location else {
            return false;
        };

        let mut is_end = true;

        self.block(block).terminator().kind().for_each_successor(|_| is_end = false);

        is_end
    }

    /// Whether others use what a storage holds after the body. A destructor ends the value that it gets, and a clause only
    /// looks at its input.
    fn outlives_body(&self, kind: &MirStorageKind) -> bool {
        match kind {
            MirStorageKind::BorrowedParameter(_) => {
                let MirUnitKey::Bound(key) = self.unit.key() else {
                    return true;
                };

                key.declared_owner().kind() != SymbolKind::Destructor && !key.kind().states_conditions()
            }
            MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_) => true,
            _ => false,
        }
    }

    /// Returns the storages whose references the body may still use from each location of a block on: those that it
    /// reads again, and those that a borrow which it still uses goes through.
    fn references_in_use(&self, block: MirBlockId) -> HashMap<BodyLocation, HashSet<MirStorageId>> {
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

        self.terms.references_in_use(block, &live)
    }
}
