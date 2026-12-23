//! Conditions about each integer of a range, most often about each element of a sequence.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use bray_bound_tree::BoundOperator::{self, Less, LessEqual};
use bray_bound_tree::StorageProjection;
use bray_symbols::TypeId;
use hashbrown::HashMap;

use super::super::super::condition::IndexSum;
use super::super::super::{ConditionPosition, ExecutionCondition, ExecutionConditionKind as K};
use super::model::{Graph, Literal, Node};
use crate::execution_guarantees::parts::ElementChoice;

/// A condition about each integer of a range, with the simplest equal values.
struct Every {
    holds: Literal,
    position: ConditionPosition,
    start: IndexSum,
    end: IndexSum,
    condition: ExecutionCondition,
    /// The condition for each integer that the facts and the goal speak of.
    known: BTreeMap<IndexSum, Literal>,
    /// The condition before the body changed elements, from the newest change on, with the integers for which that says
    /// something else.
    earlier: Vec<(ExecutionCondition, BTreeSet<IndexSum>)>,
}

impl Every {
    /// Returns the integers for which another condition says something else than this one, because the body changed an
    /// element between them. `None` means that the two aren't the same condition.
    fn changed_since(&self, other: &Self) -> Option<BTreeSet<IndexSum>> {
        self.earlier.iter().find_map(|(condition, changed)| {
            let (_, others) = other.earlier.iter().find(|(earlier, _)| earlier == condition)?;

            (self.position == other.position).then(|| changed.union(others).cloned().collect())
        })
    }
}

/// The elements and integers that the facts and a goal speak of.
#[derive(Default)]
struct Written {
    elements: Vec<(ExecutionCondition, IndexSum)>,
    integers: Vec<(TypeId, IndexSum)>,
}

/// The simplest equal value of each value.
type Simplest = HashMap<ExecutionCondition, ExecutionCondition>;

impl Graph {
    /// Adds what the conditions about each integer of a range say about the integers and elements that the facts and the
    /// goal speak of, and how such conditions follow from each other.
    pub(super) fn relate_elements(&mut self, goal: Option<&ExecutionCondition>) {
        let conditions = self
            .facts
            .iter()
            .map(|(condition, _)| condition)
            .chain(goal)
            .cloned()
            .collect::<Vec<_>>();

        let mut simplest = Simplest::new();
        let mut written = Written::default();
        let mut pending = Vec::new();
        let mut seen = HashSet::new();

        for condition in &conditions {
            self.find_written(condition, &mut simplest, &mut seen, &mut written, &mut pending);
        }

        let mut found = Vec::new();
        let mut seen = HashSet::new();

        while let Some(term) = pending.pop() {
            let simpler = self.simplest(&term, &mut simplest);

            let same = [self.literal(&term), self.literal(&simpler)];
            let same = self.add(Node::Same(same));

            self.establish(same);

            if seen.insert(simpler.clone()) {
                found.extend(self.every(&simpler, &written, &mut simplest, &mut pending));
            }
        }

        for goal in 0..found.len() {
            if self.value(found[goal].holds) != Some(true) {
                self.combine(&found, goal);
            }
        }
    }

    /// Finds the elements and integers that a condition speaks of, except those that depend on a position, and the
    /// conditions about each integer of a range in it.
    fn find_written(
        &self,
        condition: &ExecutionCondition,
        simplest: &mut Simplest,
        seen: &mut HashSet<ExecutionCondition>,
        written: &mut Written,
        ranges: &mut Vec<ExecutionCondition>,
    ) {
        let mut pending = vec![condition];

        while let Some(value) = pending.pop() {
            if !seen.insert(value.clone()) {
                continue;
            }

            pending.extend(value.children());

            if is_about_range(value) {
                ranges.push(value.clone());
            }

            if !value.names_own_positions() {
                continue;
            }

            match value.kind() {
                K::Element(sequence, index) => {
                    let sequence = self.unchanged(sequence, simplest);

                    written.elements.push((sequence, IndexSum::of(&self.simplest(index, simplest))));
                }
                K::Projection(StorageProjection::ElementFromStart(index), sequence) => {
                    let sequence = self.unchanged(sequence, simplest);

                    written.elements.push((sequence, IndexSum::constant(index.raw())));
                }
                K::Input(name) => {
                    for (length, part) in name.projections.iter().enumerate() {
                        if let StorageProjection::ElementFromStart(index) = part {
                            let mut sequence = name.clone();

                            sequence.projections = name.projections[..length].into();

                            let sequence = self.unchanged(&ExecutionCondition::new(K::Input(sequence)), simplest);

                            written.elements.push((sequence, IndexSum::constant(index.raw())));
                        }
                    }
                }
                _ => {}
            }

            if let Some(ty) = self.types.integer_type(value) {
                written.integers.push((ty, IndexSum::of(&self.simplest(value, simplest))));
            }
        }
    }

    /// Returns a value with the simplest equal values in it.
    fn simplest(&self, value: &ExecutionCondition, simplest: &mut Simplest) -> ExecutionCondition {
        if let Some(found) = simplest.get(value) {
            return found.clone();
        }

        let mut found = match value.kind() {
            // Equal contents don't make two references the same.
            K::Borrowed(_) | K::Descriptor(..) => value.clone(),
            _ => self.as_less(value.map_children(|part| self.simplest(part, simplest))),
        };

        while let Some(simpler) = self.replacements.get(&found) {
            found = simpler.clone();
        }

        simplest.insert(value.clone(), found.clone());

        found
    }

    /// Returns a comparison with the smaller side first, so that a condition and the opposite of its opposite are the
    /// same.
    fn as_less(&self, condition: ExecutionCondition) -> ExecutionCondition {
        let K::Operation(operator, operands) = condition.kind() else {
            return condition;
        };

        let (operator, [left, right]) = match (operator, &operands[..]) {
            (BoundOperator::LogicalNot, [compared]) => match compared.kind() {
                K::Operation(operator @ (Less | LessEqual), operands)
                    if operands.iter().all(|operand| self.types.is_integer(operand)) =>
                {
                    let opposite = if *operator == Less {
                        LessEqual
                    } else {
                        Less
                    };

                    (opposite, [&operands[1], &operands[0]])
                }
                _ => return condition,
            },
            (BoundOperator::Greater, [left, right]) => (Less, [right, left]),
            (BoundOperator::GreaterEqual, [left, right]) => (LessEqual, [right, left]),
            _ => return condition,
        };

        ExecutionCondition::operation(operator, vec![left.clone(), right.clone()])
    }

    /// Returns a sequence before the body changed elements of it.
    fn unchanged(&self, sequence: &ExecutionCondition, simplest: &mut Simplest) -> ExecutionCondition {
        let mut sequence = self.simplest(sequence, simplest);

        while let K::Updated { sequence: base, .. } | K::Constructed(base, _) = sequence.kind() {
            sequence = base.as_ref().clone();
        }

        sequence
    }

    /// Adds what a condition about each integer of a range says about the written ones. An equal value can have made it a
    /// condition of another kind.
    fn every(
        &mut self,
        term: &ExecutionCondition,
        written: &Written,
        simplest: &mut Simplest,
        ranges: &mut Vec<ExecutionCondition>,
    ) -> Option<Every> {
        let K::Every { position, start, end, condition } = term.kind() else {
            return None;
        };

        let position = *position;
        let condition = condition.as_ref();

        let mut earlier = vec![(condition.clone(), BTreeSet::new())];

        while let Some((condition, changed)) = earlier.last()
            && let Some((before, integers)) = condition.before_change(position)
        {
            let changed = changed.iter().cloned().chain(integers).collect();

            earlier.push((before, changed));
        }

        let mut integers = earlier.last().map(|(_, changed)| changed.clone()).unwrap_or_default();

        condition.visit_position_indices(position, &mut |sequence, index| {
            let Some(offset) = IndexSum::of(index).around(position) else {
                return;
            };

            let sequence = self.unchanged(sequence, simplest);

            integers.extend(
                written
                    .elements
                    .iter()
                    .filter(|(other, _)| *other == sequence)
                    .map(|(_, index)| index.clone().plus(&offset, &(-1).into())),
            );
        });

        if condition.uses_position_itself(position) {
            integers.extend(
                written
                    .integers
                    .iter()
                    .filter(|(ty, _)| *ty == position.ty)
                    .map(|(_, integer)| integer.clone()),
            );
        }

        let mut every = Every {
            holds: self.literal(term),
            position,
            start: IndexSum::of(start),
            end: IndexSum::of(end),
            condition: condition.clone(),
            known: BTreeMap::new(),
            earlier,
        };

        for integer in integers {
            let condition = condition.at_position(position, &integer);

            if condition.contains_unknown() {
                continue;
            }

            self.add_changed_elements(&condition);

            ranges.extend(condition.observations().filter(|part| is_about_range(part)).cloned());

            let condition = self.literal(&condition);

            let is_outside = [
                self.compared(&integer, Less, &every.start, position.ty),
                self.compared(&every.end, LessEqual, &integer, position.ty),
            ];

            self.require([!every.holds, condition].into_iter().chain(is_outside));

            every.known.insert(integer, condition);
        }

        Some(every)
    }

    /// Adds which value each element in a condition is, when the body changed elements of its sequence.
    fn add_changed_elements(&mut self, condition: &ExecutionCondition) {
        let mut pending = condition.observations().cloned().collect::<Vec<_>>();
        let mut seen = HashSet::new();

        while let Some(value) = pending.pop() {
            if value.names_position() || !seen.insert(value.clone()) {
                continue;
            }

            let choices = ElementChoice::of(&value).and_then(|choice| choice.conditions(&value, &self.types));

            for choice in choices.into_iter().flatten() {
                pending.extend(choice.observations().cloned());

                let choice = self.literal(&choice);

                self.establish(choice);
            }
        }
    }

    /// Adds how a condition about each integer of a range follows from the others, and from what holds for single
    /// integers. Each step leads from the integers before one of them to those before a later one.
    fn combine(&mut self, found: &[Every], goal: usize) {
        let every = &found[goal];
        let ty = every.position.ty;

        let others = found
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != goal)
            .filter_map(|(_, other)| Some((other, every.changed_since(other)?)))
            .collect::<Vec<_>>();

        let single = every.known.keys();
        let starts = others.iter().map(|(other, _)| &other.start);
        let ends = others.iter().map(|(other, _)| &other.end);

        let next = single.chain(starts.clone()).chain([&every.end]).collect::<BTreeSet<_>>();
        let reached = starts.chain(ends).chain([&every.start]).collect::<BTreeSet<_>>();

        let mut before = BTreeMap::new();

        for end in next.union(&reached) {
            let condition = ExecutionCondition::every_position(
                every.position,
                every.start.index(ty),
                end.index(ty),
                every.condition.clone(),
            );

            let holds = self.literal(&condition);
            let is_later = self.compared(&every.start, Less, end, ty);

            self.require([is_later, holds]);

            before.insert(*end, holds);
        }

        let same = self.add(Node::Same([before[&every.end], every.holds]));

        self.establish(same);

        let one = IndexSum::constant(1);

        for next in next {
            for (integer, holds) in &every.known {
                let is_later = self.compared(&integer.clone().plus(&one, &1.into()), Less, next, ty);

                self.require([!before[integer], !*holds, is_later, before[next]]);
            }

            for (other, changed) in &others {
                for reached in &reached {
                    // Without a change between the two conditions, the other one can start only where it starts.
                    if *reached == next || changed.is_empty() && **reached != other.start {
                        continue;
                    }

                    let mut rule = vec![
                        !before[*reached],
                        !other.holds,
                        self.compared(reached, Less, &other.start, ty),
                        self.compared(&other.end, Less, next, ty),
                        before[next],
                    ];

                    for integer in changed {
                        let is_unchanged = [
                            self.compared(integer, Less, reached, ty),
                            self.compared(next, LessEqual, integer, ty),
                        ];

                        let holds = every.known.get(integer).copied();

                        rule.push(!self.any(is_unchanged.into_iter().chain(holds)));
                    }

                    self.require(rule);
                }
            }
        }
    }

    /// Adds that one of some conditions holds.
    fn require(&mut self, conditions: impl IntoIterator<Item = Literal>) {
        let rule = self.any(conditions);

        self.establish(rule);
    }

    fn compared(&mut self, left: &IndexSum, operator: BoundOperator, right: &IndexSum, ty: TypeId) -> Literal {
        self.literal(&left.compared(operator, right, ty))
    }
}

/// Whether a condition is about each integer of a range, and doesn't depend on a position itself.
fn is_about_range(condition: &ExecutionCondition) -> bool {
    matches!(condition.kind(), K::Every { .. }) && condition.names_own_positions()
}
