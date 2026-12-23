use std::collections::HashMap;

use bray_ir::MirBlockId;
use bray_symbols::{PredicateDomain, SemanticValueStoreError};

use super::super::find::{BodyPremises, KnownFacts};
use super::super::operations::BlockPass;
use super::changed::{ChangedValue, ValueTerms};
use super::implied::or;
use super::points::ValuePoints;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::dataflow::BodyLocation;
use crate::body::facts::BodyFacts;
use crate::body::obligations::UnprovenValue;
use crate::body::terms::{NamePoint, TermsAt};
use crate::execution_guarantees::Facts;
use crate::execution_guarantees::parts::overlay;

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
pub(in crate::body::known) struct ValueChecks<'find, 'body> {
    pub(in crate::body::known) decided: DecidedValues,
    points: ValuePoints<'find, 'body>,
}

impl<'find, 'body> ValueChecks<'find, 'body> {
    pub(in crate::body::known) fn new(premises: &'find BodyPremises<'body>, block: MirBlockId) -> Self {
        Self {
            decided: DecidedValues::default(),
            points: ValuePoints::new(premises, block, None),
        }
    }
}

impl BlockPass<'_, '_> {
    /// Decides whether the values that a location creates, uses whole or is done with satisfy what their types require.
    pub(in crate::body::known) fn check_values(
        &mut self,
        location: BodyLocation,
        terms: &TermsAt<'_>,
    ) -> Result<(), SemanticValueStoreError> {
        if !self.premises.requires_ordinary_of_values() {
            return Ok(());
        }

        let terms = ValueTerms { contents: terms, owners: None };

        for (at, values) in self.values.points.at(location, terms) {
            self.decide_values(values, at)?;
        }

        Ok(())
    }

    /// Decides whether values satisfy what their types require, from what holds so far.
    fn decide_values(&mut self, values: Vec<ChangedValue>, at: BodyLocation) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        for value in values
            .into_iter()
            .filter(|value| premises.requires_of(value, PredicateDomain::Value))
        {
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
        if !self.requires_ordinary_of_values() {
            return Ok(());
        }

        for target in self.meeting_targets(block) {
            let named = self.named_at(NamePoint::Meeting(target));
            let changed = self.meeting_values(self.terms, &named, block, target, None, None);

            let undecided = changed
                .into_iter()
                .filter(|value| {
                    self.requires_of(value, PredicateDomain::Value) && !known.values.contains(self.facts, value, block)
                })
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
                trusted: false,
                is_only_reached: false,
            };

            decided.unproven.push((value.clone(), unproven));
        }

        if is_proven {
            decided.proven.insert(value, self.facts.block(at));
        }

        Ok(())
    }
}
