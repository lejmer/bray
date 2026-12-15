use std::collections::{HashMap, HashSet};

use bray_ir::{
    MirBlockId, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection,
    MirStorageId, MirStorageKind, MirUnitKey,
};
use bray_symbols::{SemanticValueStoreError, SymbolKind};

use super::super::find::{BodyPremises, KnownFacts};
use super::super::merges::replace;
use super::super::operations::BlockPass;
use super::changed::{ChangedValue, Where};
use super::implied::or;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::completion::completion_at;
use crate::body::dataflow::{BodyLocation, solve_backward};
use crate::body::facts::BodyFacts;
use crate::body::liveness::LivenessAnalysis;
use crate::body::obligations::UnprovenValue;
use crate::body::parts::overlay;
use crate::body::terms::{NamePoint, TermsAt, WrittenPlace};
use crate::execution_guarantees::Facts;

/// Which changed values a body has decided.
#[derive(Clone, Debug, Default)]
pub(in crate::body::known) struct DecidedValues {
    /// A block that proves what each value has to satisfy.
    proven: HashMap<ChangedValue, MirBlockId>,
    unproven: Vec<(ChangedValue, UnprovenValue)>,
}

impl DecidedValues {
    /// Whether the body already decided a value on the way to a block. What it doesn't prove, it reports once.
    fn contains(&self, facts: &BodyFacts, value: &ChangedValue, block: MirBlockId) -> bool {
        self.proven.get(value).is_some_and(|proven| facts.dominates(*proven, block))
            || self.unproven.iter().any(|(unproven, _)| unproven == value)
    }

    pub(in crate::body::known) fn extend(&mut self, other: Self) {
        self.proven.extend(other.proven);
        self.unproven.extend(other.unproven);
    }

    /// Returns the requirements that the body doesn't prove.
    pub(in crate::body::known) fn unproven(&self) -> impl Iterator<Item = &UnprovenValue> {
        self.unproven.iter().map(|(_, unproven)| unproven)
    }
}

/// How the values of a block are checked as a pass goes through it.
#[derive(Default)]
pub(in crate::body::known) struct ValueChecks {
    pub(in crate::body::known) decided: DecidedValues,
    /// The location that the pass visited last.
    last: Option<BodyLocation>,
    /// The storages whose references the block may still use from each location on, once the pass needs to know.
    in_use: Option<HashMap<BodyLocation, HashSet<MirStorageId>>>,
}

impl BlockPass<'_, '_> {
    /// Decides whether the values that a location creates, uses whole or is done with satisfy what their types require.
    pub(in crate::body::known) fn check_values(
        &mut self,
        location: BodyLocation,
        terms: &TermsAt<'_>,
    ) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        if premises.clauses.types.is_empty() {
            return Ok(());
        }

        let last = self.values.last.replace(location);

        // What the last operation did shows in the terms only now.
        if let Some(last @ BodyLocation::Operation(id)) = last {
            let mut created = Vec::new();

            premises.add_created(id, terms, &mut created);
            self.decide_values(created, last)?;
        }

        let dropped = self.dropped(location, terms);

        self.decide_values(dropped, last.unwrap_or(location))?;

        let mut used = Vec::new();

        premises.add_used(location, terms, &mut used);
        premises.add_lent(location, terms, &mut used);

        self.decide_values(used, location)
    }

    /// Returns the changed values that the body is done with at a location although others use them next: what it changed
    /// behind a reference that it doesn't use any more, and at its end also what it changed in storage that it doesn't
    /// own.
    fn dropped(&mut self, location: BodyLocation, terms: &TermsAt<'_>) -> Vec<ChangedValue> {
        let premises = self.premises;
        let is_end = premises.ends_at(location);
        let mut dropped = Vec::new();

        for (id, storage) in premises.unit.storages_with_ids() {
            if is_end && premises.outlives_body(storage.kind()) {
                let held = terms.readable(terms.held_in(id));

                premises.add_changed(&held, storage.ty(), Where::Anywhere, &mut dropped);
            }

            let mut behind = Vec::new();

            if premises.terms.carries_borrows(storage.ty()) {
                premises.add_changed(terms.held_in(id), storage.ty(), Where::BehindReferences, &mut behind);
            }

            if behind.is_empty() {
                continue;
            }

            let in_use = self.values.in_use.get_or_insert_with(|| premises.references_in_use(self.block));

            if in_use[&location].contains(&id) {
                continue;
            }

            // Each block before this one already decided what it was done with itself.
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

            dropped.extend(
                behind
                    .into_iter()
                    .map(|changed| ChangedValue { term: terms.readable(&changed.term), ..changed }),
            );
        }

        dropped
    }

    /// Decides whether values satisfy what their types require, from what holds so far.
    fn decide_values(&mut self, values: Vec<ChangedValue>, at: BodyLocation) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        for value in values {
            let decided = [&self.known.values, &self.values.decided];

            // A requirement that uses the whole value it is about is circular wherever it does.
            let is_decided = decided
                .iter()
                .any(|decided| decided.contains(premises.facts, &value, self.block))
                || premises.is_own_value(&value.term)
                    && decided
                        .iter()
                        .any(|decided| decided.unproven.iter().any(|(other, _)| premises.is_own_value(&other.term)));

            if !is_decided {
                let mut facts = self.take_facts();

                premises.decide_value(value, at, &mut facts, &mut self.failed, &mut self.values.decided)?;

                self.facts = Some(facts);
            }
        }

        Ok(())
    }
}

impl BodyPremises<'_> {
    /// Decides whether the values that get a new name where an edge out of a block meets other paths satisfy what their
    /// types require.
    pub(in crate::body::known) fn check_meeting_values(
        &self,
        known: &mut KnownFacts,
        block: MirBlockId,
    ) -> Result<(), SemanticValueStoreError> {
        if self.clauses.types.is_empty() {
            return Ok(());
        }

        let mut targets = Vec::new();

        self.block(block).terminator().kind().for_each_successor(|target| {
            if self.facts.entry_count(target) > 1 && !targets.contains(&target) {
                targets.push(target);
            }
        });

        for target in targets {
            let changed = self.meeting_values(block, target);

            let undecided = changed
                .into_iter()
                .filter(|value| !known.values.contains(self.facts, value, block))
                .collect::<Vec<_>>();

            if undecided.is_empty() {
                continue;
            }

            let mut facts = self.after_edge(known, block, target);
            let mut decided = DecidedValues::default();

            for value in undecided {
                let at = BodyLocation::Terminator(block);

                self.decide_value(value, at, &mut facts, &mut known.failed, &mut decided)?;
            }

            known.values.extend(decided);
        }

        Ok(())
    }

    /// Returns the changed values that get a new name at `target`, as they are on the edges from `block`.
    fn meeting_values(&self, block: MirBlockId, target: MirBlockId) -> Vec<ChangedValue> {
        let types = self.groups.types();
        let named = self.named_at(NamePoint::Meeting(target));

        let named = named
            .iter()
            .filter_map(|named| Some((&named.term, types.type_of(&named.term)?)))
            .filter(|(_, ty)| !types.scalars.contains_key(ty))
            .collect::<Vec<_>>();

        let mut changed = Vec::new();

        if named.is_empty() {
            return changed;
        }

        for (_, met) in self.terms.met_values(target).iter().filter(|(from, _)| *from == block) {
            for (named, ty) in &named {
                let incoming = replace(named, &|term| {
                    met.iter().find(|(name, _)| name == term).map(|(_, held)| held.clone())
                });

                self.add_changed(&incoming, *ty, Where::Anywhere, &mut changed);
            }
        }

        changed
    }

    /// Decides whether a value satisfies what its type requires.
    fn decide_value(
        &self,
        value: ChangedValue,
        at: BodyLocation,
        facts: &mut Facts,
        failed: &mut Vec<ExecutionCondition>,
        decided: &mut DecidedValues,
    ) -> Result<(), SemanticValueStoreError> {
        let requirement = &self.clauses.types[&value.ty];
        let before = overlay(&value.term).0;

        // What the value was before the body changed it satisfied the requirements too.
        self.add_implied(facts, before);

        // A value that isn't there needs to satisfy nothing.
        let missing = self.missing(before).unwrap_or_default();
        let goals = self.requirements(&value.term, value.ty)?;
        let mut is_proven = true;

        for (goal, condition) in goals.into_iter().zip(&requirement.conditions) {
            let goal = or(missing.clone(), goal);

            if self.prove(facts, &goal) {
                continue;
            }

            is_proven = false;
            failed.push(goal);

            let unproven = UnprovenValue {
                source: source(self.unit, at),
                declaration: requirement.declaration,
                condition: *condition,
            };

            decided.unproven.push((value.clone(), unproven));
        }

        if is_proven {
            decided.proven.insert(value, self.facts.block(at));
        }

        Ok(())
    }

    /// Adds the changed values in a value that a location uses. A reference in a value is a borrow that the body just
    /// made: the borrow of the program used what it reaches already, and one that lowering makes to reach a place
    /// doesn't use it.
    fn add_used_operand(&self, operand: &MirOperand, terms: &TermsAt<'_>, used: &mut Vec<ChangedValue>) {
        if let MirOperand::Value(value) = operand {
            let ty = self.unit.value(*value).expect("an operand belongs to its body").ty();

            if self.constants.unborrowed_type(ty) == ty {
                self.add_operand(operand, terms, used);
            }
        }
    }

    /// Adds the value that an operation creates, given the terms right after it.
    fn add_created(&self, operation: MirOperationId, terms: &TermsAt<'_>, created: &mut Vec<ChangedValue>) {
        let operation = self.operation(operation);

        if let (MirOperationKind::Construct(_), Some(result)) = (operation.kind(), operation.result()) {
            self.add_operand(&MirOperand::Value(result), terms, created);
        }
    }

    /// Adds the changed values in a value that the body already read.
    fn add_operand(&self, operand: &MirOperand, terms: &TermsAt<'_>, found: &mut Vec<ChangedValue>) {
        if let MirOperand::Value(value) = operand {
            let ty = self.unit.value(*value).expect("an operand belongs to its body").ty();

            self.add_changed(&terms.observed(operand), ty, Where::Anywhere, found);
        }
    }

    /// Adds the changed values that a location uses whole: those that it reads, moves, borrows or passes on, and those
    /// around a write that terms can't follow, which get a new name.
    fn add_used(&self, location: BodyLocation, terms: &TermsAt<'_>, used: &mut Vec<ChangedValue>) {
        let add_effect = |storage, projections: &[MirProjection], effect, used: &mut Vec<_>| {
            if matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Move | MirPlaceEffect::Borrow(_)) {
                self.add_changed_in(&self.place(storage, projections), terms, used);
            }
        };

        match location {
            BodyLocation::Operation(id) => {
                let operation = self.operation(id);

                operation
                    .kind()
                    .for_each_operand(|operand| self.add_used_operand(operand, terms, used));

                // A pointer that lowering makes to reach a place doesn't use what is there.
                if !self.reaches_place(operation) {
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

                    for argument in successor.arguments() {
                        argument.for_each_operand(|operand| self.add_used_operand(operand, terms, used));
                    }
                });
            }
        }

        for written in terms.written_places(location) {
            let followed = terms.followed(&written);

            if followed < written.projections.len() {
                let around = self.place(written.storage, &written.projections[..followed]);

                self.add_changed_in(&around, terms, used);
                self.add_around(&written, followed, terms, used);
            }
        }
    }

    /// Adds the values around a written place, as they are after the write. `from` is the number of projections that
    /// lead to the outermost one.
    fn add_around(&self, written: &WrittenPlace, from: usize, terms: &TermsAt<'_>, found: &mut Vec<ChangedValue>) {
        for before in from..written.projections.len() {
            let around = &written.projections[..before];
            let ty = self.place(written.storage, around).ty();

            // What lies behind a raw pointer is the duty of the trusted code that uses it.
            if self.clauses.types.contains_key(&ty) && !self.follow_pointer(around) {
                let value = ChangedValue { term: terms.with_written(written, before), ty };

                if !found.contains(&value) {
                    found.push(value);
                }
            }
        }
    }

    /// Adds the values that others can change a part of, because the body completes while something that outlives it
    /// still borrows that part.
    fn add_lent(&self, location: BodyLocation, terms: &TermsAt<'_>, lent: &mut Vec<ChangedValue>) {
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
