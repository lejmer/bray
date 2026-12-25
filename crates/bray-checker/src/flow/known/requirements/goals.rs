use std::collections::HashMap;
use std::rc::Rc;

use bray_ir::MirBlockId;
use bray_symbols::{PredicateDomain, SemanticValueStoreError};

use super::super::find::{BodyPremises, KnownFacts};
use super::super::operations::BlockPass;
use super::breaks::{EarlierValue, PathPoint, UnprovenGoal};
use super::changed::{ChangedValue, OtherChanges, ValueTerms};
use super::implied::or;
use super::points::{ValuePoint, ValuePoints};
use crate::ExecutionCondition;
use crate::execution_guarantees::Facts;
use crate::execution_guarantees::parts::overlay;
use crate::flow::dataflow::BodyLocation;
use crate::flow::facts::BodyFacts;
use crate::flow::terms::{BodyTerms, NamePoint, NamedValue, TermsAt};
use crate::flow::unproven::UnprovenValue;

/// Which changed values a body has decided.
#[derive(Clone, Debug, Default)]
pub(in crate::flow::known) struct DecidedValues {
    /// A block that proves what each value has to satisfy.
    proven: HashMap<ChangedValue, MirBlockId>,
    unproven: Vec<UnprovenGoal>,
}

impl DecidedValues {
    /// Whether the body already proved a value on the way to a block. A value that lacks something counts again at each
    /// place, because the errors name the place that tells the most.
    fn contains(&self, facts: &BodyFacts, value: &ChangedValue, block: MirBlockId) -> bool {
        self.proven.get(value).is_some_and(|proven| facts.dominates(*proven, block))
    }

    pub(in crate::flow::known) fn extend(&mut self, other: Self) {
        self.proven.extend(other.proven);
        self.unproven.extend(other.unproven);
    }

    /// Returns the requirements that the body doesn't prove.
    pub(in crate::flow::known) fn unproven(&self) -> impl Iterator<Item = &UnprovenGoal> {
        self.unproven.iter()
    }
}

/// How the values of a block are checked as a pass goes through it.
pub(in crate::flow::known) struct ValueChecks<'find, 'body> {
    pub(in crate::flow::known) decided: DecidedValues,
    points: ValuePoints<'find, 'body>,
}

impl<'find, 'body> ValueChecks<'find, 'body> {
    pub(in crate::flow::known) fn new(premises: &'find BodyPremises<'body>, block: MirBlockId) -> Self {
        Self {
            decided: DecidedValues::default(),
            points: ValuePoints::new(premises, block, OtherChanges::None),
        }
    }
}

impl BlockPass<'_, '_> {
    /// Decides whether the values that a location creates, uses whole or is done with satisfy what their types require.
    pub(in crate::flow::known) fn check_values(
        &mut self,
        location: BodyLocation,
        terms: &TermsAt<'_>,
    ) -> Result<(), SemanticValueStoreError> {
        if !self.premises.requires_ordinary_of_values() {
            return Ok(());
        }

        let terms = ValueTerms { contents: terms, owners: None };

        let points = self.values.points.at(location, terms);

        self.decide_values(points, location)
    }

    /// Decides whether values satisfy what their types require, from what holds so far.
    fn decide_values(&mut self, points: Vec<ValuePoint>, at: BodyLocation) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        for point in points
            .into_iter()
            .filter(|point| premises.requires_of(&point.value, PredicateDomain::Value))
        {
            let decided = [&self.known.values, &self.values.decided];

            // A requirement that uses the whole value it is about is circular wherever it does.
            let is_decided = decided
                .iter()
                .any(|decided| decided.contains(premises.facts, &point.value, self.block))
                || premises.is_own_value(&point.value.term)
                    && decided
                        .iter()
                        .any(|decided| decided.unproven.iter().any(|other| premises.is_own_value(&other.value.term)));

            if !is_decided {
                let mut facts = self.take_facts();

                premises.decide_value(point, at, &mut facts, &mut self.failed, &mut self.values.decided)?;

                self.facts = Some(facts);
            }
        }

        Ok(())
    }
}

impl BodyPremises<'_> {
    /// Returns what the types of values require and the body doesn't prove. A change that breaks a requirement for several
    /// later uses says it once.
    pub(in crate::flow) fn unproven_values(
        &self,
        known: &KnownFacts,
    ) -> Result<Vec<UnprovenValue>, SemanticValueStoreError> {
        let mut unproven = Vec::new();

        let is_shown = |point, value: &EarlierValue| {
            let mut facts = match point {
                PathPoint::Before(location) => self.at(known, location),
                PathPoint::Edge(from, to) => self.after_edge(known, from, to),
            };

            self.add_implied(&mut facts, &value.base);

            let missing = self.missing(&value.base).unwrap_or_default();

            value
                .conditions
                .iter()
                .all(|condition| self.prove(&mut facts, &or(missing.clone(), condition.clone())))
        };

        for goal in known.values.unproven() {
            let value = self.unproven_value(goal, None, is_shown)?;

            if !value.adds_to(&mut unproven) {
                unproven.push(value);
            }
        }

        Ok(unproven)
    }

    /// Returns the values that the body makes or changes, each with the location before which it has to satisfy what its
    /// type requires. `owners` are terms that tell the values apart by more than what they contain, and `named` says which
    /// values those terms name at a point.
    pub(in crate::flow::known) fn changed_values(
        &self,
        owners: &BodyTerms<'_>,
        named: impl Fn(NamePoint) -> Rc<[NamedValue]>,
        others: OtherChanges<'_>,
    ) -> Vec<(BodyLocation, ValuePoint)> {
        let mut found = Vec::new();
        let mut values = ValuePoints::new(self, self.unit.entry(), others);

        for block in self.facts.order() {
            values.enter(*block);

            self.terms.visit_block_with_owners(owners, *block, |location, contents, owned| {
                let terms = ValueTerms { contents, owners: Some(owned) };

                // What holds before a location is what holds after the last operation.
                found.extend(values.at(location, terms).into_iter().map(|point| (location, point)));
            });

            // Where paths meet, the terms of owners name the values, and each edge says what they contain.
            for target in self.meeting_targets(*block) {
                let named = named(NamePoint::Meeting(target));
                let changed = self.meeting_values(owners, &named, *block, target, Some(self.terms), others);
                let end = BodyLocation::Terminator(*block);

                found.extend(changed.into_iter().map(|value| (end, ValuePoint::concerned(value))));
            }
        }

        found
    }

    /// Decides whether the values that get a new name where an edge out of a block meets other paths satisfy what their
    /// types require.
    pub(in crate::flow::known) fn check_meeting_values(
        &self,
        known: &mut KnownFacts,
        block: MirBlockId,
    ) -> Result<(), SemanticValueStoreError> {
        if !self.requires_ordinary_of_values() {
            return Ok(());
        }

        for target in self.meeting_targets(block) {
            let named = self.named_at(NamePoint::Meeting(target));
            let changed = self.meeting_values(self.terms, &named, block, target, None, OtherChanges::None);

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

                self.decide_value(ValuePoint::concerned(value), at, &mut facts, &mut known.failed, &mut decided)?;
            }

            known.values.extend(decided);
        }

        Ok(())
    }

    /// Decides whether a value satisfies what its type requires.
    fn decide_value(
        &self,
        point: ValuePoint,
        at: BodyLocation,
        facts: &mut Facts,
        failed: &mut Vec<ExecutionCondition>,
        decided: &mut DecidedValues,
    ) -> Result<(), SemanticValueStoreError> {
        let ValuePoint { value, is_released } = point;
        let requirement = &self.clauses.types[&value.ty];
        let before = overlay(&value.term).0;

        // What the value was before the body changed it satisfied the requirements too.
        self.add_implied(facts, before);

        // A value that isn't there needs to satisfy nothing.
        let missing = self.missing(before).unwrap_or_default();
        let goals = self.requirements(&value.term, value.ty)?;
        let mut is_proven = true;

        for (goal, condition) in goals.into_iter().zip(&requirement.conditions) {
            // The terms of what values contain don't say which storage a place names.
            if condition.is_some_and(|condition| self.names_storage(condition)) {
                continue;
            }

            let goal = or(missing.clone(), goal);

            if self.prove(facts, &goal) {
                continue;
            }

            is_proven = false;
            failed.push(goal);

            decided.unproven.push(UnprovenGoal {
                value: value.clone(),
                condition: *condition,
                at,
                is_released,
            });
        }

        if is_proven {
            decided.proven.insert(value, self.facts.block(at));
        }

        Ok(())
    }
}
