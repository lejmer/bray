use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_symbols::TypeId;
use num_bigint::{BigInt, Sign};

use super::super::memo::ConditionMemo;
use super::super::{ConditionPosition, ExecutionCondition, ExecutionConditionKind as K};

/// A sum of values, each as often as its count says, and an integer.
#[derive(Clone, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::execution_guarantees) struct IndexSum {
    values: BTreeMap<ExecutionCondition, BigInt>,
    constant: BigInt,
}

/// The index of an element that a condition speaks of.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum ElementIndex {
    Value(ExecutionCondition),
    Constant(u32),
}

impl IndexSum {
    pub(in crate::execution_guarantees) fn constant(constant: impl Into<BigInt>) -> Self {
        Self { constant: constant.into(), ..Self::default() }
    }

    /// Returns what an index adds up.
    pub(in crate::execution_guarantees) fn of(index: &ExecutionCondition) -> Self {
        let mut sum = Self::default();

        sum.add(index, &1.into());

        sum
    }

    fn add(&mut self, value: &ExecutionCondition, count: &BigInt) {
        let value = value.computed_value();

        if let Some((_, integer)) = value.integer() {
            self.constant += integer * count;

            return;
        }

        match value.kind() {
            K::Operation(BoundOperator::Add, operands) => operands.iter().for_each(|part| self.add(part, count)),
            K::Operation(BoundOperator::Subtract, operands) => {
                let (last, first) = operands.split_last().expect("a subtraction has an operand");

                first.iter().for_each(|part| self.add(part, count));
                self.add(last, &-count);
            }
            _ => self.add_value(value.clone(), count.clone()),
        }
    }

    fn add_value(&mut self, value: ExecutionCondition, count: BigInt) {
        let total = self.values.entry(value).or_default();

        *total += count;

        if total.sign() == Sign::NoSign {
            self.values.retain(|_, count| count.sign() != Sign::NoSign);
        }
    }

    /// Returns this sum and another one `count` times.
    pub(in crate::execution_guarantees) fn plus(mut self, other: &Self, count: &BigInt) -> Self {
        for (value, times) in &other.values {
            self.add_value(value.clone(), times * count);
        }

        self.constant += &other.constant * count;

        self
    }

    /// Returns the sum without the position, when the sum has the position once and nothing else depends on it.
    pub(in crate::execution_guarantees) fn around(mut self, position: ConditionPosition) -> Option<Self> {
        let count = self.values.remove(&ExecutionCondition::new(K::Position(position)))?;

        (count == 1.into() && !self.values.keys().any(ExecutionCondition::names_position)).then_some(self)
    }

    /// Returns the integer that the sum is, when it doesn't depend on a value.
    pub(in crate::execution_guarantees) fn integer(&self) -> Option<&BigInt> {
        self.values.is_empty().then_some(&self.constant)
    }

    /// Returns that this sum is less than another one, or as an alternative that it is at most equal to it.
    pub(in crate::execution_guarantees) fn compared(
        &self,
        operator: BoundOperator,
        other: &Self,
        ty: TypeId,
    ) -> ExecutionCondition {
        let difference = self.clone().plus(other, &(-1).into());

        let (mut left, mut right) = (Self::default(), Self::default());

        for (value, count) in difference.values {
            if count.sign() == Sign::Minus {
                right.add_value(value, -count);
            } else {
                left.add_value(value, count);
            }
        }

        if difference.constant.sign() == Sign::Minus {
            right.constant = -difference.constant;
        } else {
            left.constant = difference.constant;
        }

        ExecutionCondition::operation(operator, vec![left.index(ty), right.index(ty)])
    }

    /// Returns what has to be added so that the sum subtracts nothing, when `other` is added already.
    fn missing(&self, mut other: Self) -> Self {
        for (value, count) in &self.values {
            let added = other.values.get(value).cloned().unwrap_or_default();

            if count.sign() == Sign::Minus && -count > added {
                other.values.insert(value.clone(), -count);
            }
        }

        other.constant = other.constant.max(-&self.constant);

        other
    }

    /// Returns the sum as an index of type `ty`.
    pub(in crate::execution_guarantees) fn index(&self, ty: TypeId) -> ExecutionCondition {
        let literal = |value| ExecutionCondition::integer_literal(ty, value);

        let times = |value: &ExecutionCondition, count: BigInt| {
            if count == 1.into() {
                value.clone()
            } else {
                ExecutionCondition::operation(BoundOperator::Multiply, vec![literal(count), value.clone()])
            }
        };

        let (added, removed): (Vec<_>, Vec<_>) = self.values.iter().partition(|(_, count)| count.sign() == Sign::Plus);

        let sum = added
            .into_iter()
            .map(|(value, count)| times(value, count.clone()))
            .reduce(|left, right| ExecutionCondition::operation(BoundOperator::Add, vec![left, right]));

        // Without an added value, the integer comes first.
        let (sum, constant) = match sum {
            Some(sum) => (sum, self.constant.clone()),
            None => (literal(self.constant.clone()), BigInt::ZERO),
        };

        let sum = removed.into_iter().fold(sum, |sum, (value, count)| {
            ExecutionCondition::operation(BoundOperator::Subtract, vec![sum, times(value, -count)])
        });

        let operator = match constant.sign() {
            Sign::NoSign => return sum,
            Sign::Plus => BoundOperator::Add,
            Sign::Minus => BoundOperator::Subtract,
        };

        ExecutionCondition::operation(operator, vec![sum, literal(constant.magnitude().clone().into())])
    }
}

impl ExecutionCondition {
    /// Returns that a condition holds for every integer from `start` up to, but not including, `end`. In `condition`,
    /// `variable` stands for the integer, which has type `ty`.
    pub(crate) fn every(variable: &Self, ty: TypeId, start: Self, end: Self, condition: &Self) -> Self {
        let position = ConditionPosition { level: condition.highest_level() + 1, ty };
        let named = Self::new(K::Position(position));

        let condition =
            condition.substitute_values(&|value| (value == variable).then(|| named.clone()), &ConditionMemo::default());

        Self::every_position(position, start, end, condition)
    }

    /// Returns that a condition holds for every integer from `start` up to, but not including, `end`, which `position`
    /// names in the condition.
    ///
    /// Conditions about the same elements become the same term: the first index of an element is the position itself.
    pub(in crate::execution_guarantees) fn every_position(
        position: ConditionPosition,
        start: Self,
        end: Self,
        condition: Self,
    ) -> Self {
        // Each element would need trusted evidence of its own, which the proofs don't look for.
        if [&start, &end, &condition].into_iter().any(Self::contains_unknown) || condition.contains_trusted() {
            return Self::unknown();
        }

        let count = IndexSum::of(&end).plus(&IndexSum::of(&start), &(-1).into());

        if matches!(condition.kind(), K::Boolean(true)) || count.integer().is_some_and(|count| count <= &BigInt::ZERO) {
            return Self::boolean(true);
        }

        if let Some(value) = condition.constant_for_each(position, &start, &end) {
            return Self::boolean(value);
        }

        if !condition.names(position) {
            let is_empty = Self::operation(BoundOperator::LessEqual, vec![end, start]);

            return Self::operation(BoundOperator::LogicalOr, vec![is_empty, condition]);
        }

        let first = condition
            .index_offsets(position)
            .into_iter()
            .min()
            .filter(|first| *first != IndexSum::default());

        let Some(first) = first else {
            return Self::new(K::Every {
                position,
                start: Arc::new(start),
                end: Arc::new(end),
                condition: Arc::new(condition),
            });
        };

        let shifted = |bound: &Self| IndexSum::of(bound).plus(&first, &1.into()).index(position.ty);
        let named = IndexSum::of(&Self::new(K::Position(position)));

        Self::new(K::Every {
            position,
            start: Arc::new(shifted(&start)),
            end: Arc::new(shifted(&end)),
            condition: Arc::new(condition.at_position(position, &named.plus(&first, &(-1).into()))),
        })
    }

    /// Returns the conditions about each integer of a range that this one consists of.
    pub(crate) fn ranges(&self) -> Vec<&Self> {
        let mut ranges = Vec::new();
        let mut pending = vec![self];

        while let Some(condition) = pending.pop() {
            if matches!(condition.kind(), K::Every { .. }) {
                ranges.push(condition);
            } else {
                pending.extend(condition.children());
            }
        }

        ranges
    }

    /// Returns what a condition about each integer of a range says about those that a loop has visited, or hasn't visited
    /// yet, when the loop starts with `first` and `counter` is the next integer.
    pub(crate) fn visited(&self, counter: &Self, first: &Self) -> Vec<Self> {
        let K::Every { position, start, end, condition } = self.kind() else {
            return Vec::new();
        };

        let (counter, minus) = (IndexSum::of(counter), BigInt::from(-1));

        // The loop can count from another integer than the condition, such as from the second element on.
        let counted = |bound: &Self| {
            let distance = counter.clone().plus(&IndexSum::of(first), &minus);

            [
                counter.clone(),
                distance.plus(&IndexSum::of(bound), &1.into()),
            ]
        };

        let bound = |sum: &IndexSum| sum.index(position.ty);
        let every = |start, end| Self::every_position(*position, start, end, condition.as_ref().clone());

        let before = counted(start).map(|counter| every(start.as_ref().clone(), bound(&counter)));
        let after = counted(end).map(|counter| every(bound(&counter), end.as_ref().clone()));

        before.into_iter().chain(after).collect()
    }

    /// Returns what a condition about each integer of a range says about `integer`.
    pub(crate) fn for_integer(&self, integer: &Self) -> Option<Self> {
        let K::Every { position, condition, .. } = self.kind() else {
            return None;
        };

        Some(condition.at_position(*position, &IndexSum::of(integer)))
    }

    /// Returns what the condition says about the integer that a round of a loop adds to a range in it. `at_start` is the
    /// condition at the start of the round, where that integer is the end of the range.
    pub(crate) fn of_round(&self, at_start: &Self) -> Option<Self> {
        fn visit(condition: &ExecutionCondition, added: &IndexSum) -> ExecutionCondition {
            match condition.kind() {
                K::Every { position, condition, .. } => condition.at_position(*position, added),
                _ => condition.map_children(|child| visit(child, added)),
            }
        }

        let end = |condition: &Self| match condition.ranges().first()?.kind() {
            K::Every { end, .. } => Some(IndexSum::of(end)),
            _ => None,
        };

        let added = end(at_start).filter(|added| end(self).is_some_and(|end| end != *added))?;
        let of_round = visit(self, &added);

        (!of_round.contains_unknown()).then_some(of_round)
    }

    /// Returns, for each index of an element in this condition, what the condition says with `counter` as that index.
    pub(crate) fn with_index(&self, counter: &Self) -> BTreeSet<Self> {
        let index_of = |value: &Self| match value.kind() {
            K::Element(_, index) if !index.names_position() => Some(ElementIndex::Value(index.as_ref().clone())),
            K::Projection(StorageProjection::ElementFromStart(index), _) => Some(ElementIndex::Constant(index.raw())),
            _ => None,
        };

        let indices = self.observations().filter_map(index_of).collect::<BTreeSet<_>>();

        indices
            .into_iter()
            .map(|index| {
                let replaced = |value: &Self| match value.kind() {
                    K::Element(sequence, _) | K::Projection(_, sequence)
                        if index_of(value).as_ref() == Some(&index) =>
                    {
                        Some(sequence.as_ref().clone().element(counter.clone()))
                    }
                    _ => matches!(&index, ElementIndex::Value(index) if index == value).then(|| counter.clone()),
                };

                self.substitute_values(&replaced, &ConditionMemo::default())
            })
            .filter(|condition| condition != self)
            .collect()
    }

    /// Returns that this condition about elements at `counter` holds for each integer from `first` up to `counter`, when
    /// it is about such an element.
    pub(crate) fn for_visited(&self, counter: &Self, first: &Self, ty: TypeId) -> Option<Self> {
        let is_about_element = self.observations().any(|value| match value.kind() {
            K::Element(_, index) => index.observations().any(|part| part == counter),
            _ => false,
        });

        is_about_element.then(|| Self::every(counter, ty, first.clone(), counter.clone(), self))
    }

    /// Returns whether the condition holds for each integer between two literals, when nothing else decides it.
    fn constant_for_each(&self, position: ConditionPosition, start: &Self, end: &Self) -> Option<bool> {
        /// More steps than this would take too long for a term that many proofs can build.
        const MOST_STEPS: u32 = 1024;

        let (Some((_, start)), Some((_, end))) = (start.integer(), end.integer()) else {
            return None;
        };

        if !self.values().is_empty() || &end - &start > MOST_STEPS.into() {
            return None;
        }

        let mut integer = start;

        while integer < end {
            let value = IndexSum::constant(integer.clone());

            match self.at_position(position, &value).kind() {
                K::Boolean(true) => integer += 1,
                K::Boolean(false) => return Some(false),
                _ => return None,
            }
        }

        Some(true)
    }

    /// Whether the condition speaks of the integer that a position names, and not only of positions of the conditions
    /// inside it.
    fn names(&self, position: ConditionPosition) -> bool {
        self.names_position()
            && match self.kind() {
                K::Position(named) => *named == position,
                K::Every { position: own, .. } if *own == position => false,
                _ => self.children().any(|child| child.names(position)),
            }
    }

    /// Whether each position that a part of the condition names belongs to a condition inside it.
    pub(crate) fn names_own_positions(&self) -> bool {
        fn is_closed(condition: &ExecutionCondition, own: &mut Vec<ConditionPosition>) -> bool {
            if !condition.names_position() {
                return true;
            }

            match condition.kind() {
                K::Position(position) => own.contains(position),
                K::Every { position, start, end, condition } => {
                    if !is_closed(start, own) || !is_closed(end, own) {
                        return false;
                    }

                    own.push(*position);

                    let is_closed = is_closed(condition, own);

                    own.pop();

                    is_closed
                }
                _ => condition.children().all(|child| is_closed(child, own)),
            }
        }

        is_closed(self, &mut Vec::new())
    }

    /// Returns the condition about a sequence as it was before other values replaced some of its elements, with the
    /// integers for which the condition speaks of such an element. `None` means that it speaks of no changed sequence.
    pub(in crate::execution_guarantees) fn before_change(
        &self,
        position: ConditionPosition,
    ) -> Option<(Self, Vec<IndexSum>)> {
        let mut indices = Vec::new();

        self.visit_position_indices(position, &mut |sequence, index| {
            indices.push((sequence.clone(), IndexSum::of(index).around(position)));
        });

        let (changed, base, elements) = indices.iter().find_map(|(sequence, _)| {
            let (base, elements) = sequence.changed_elements()?;

            Some((sequence, base, elements))
        })?;

        let mut integers = Vec::new();

        for (sequence, offset) in &indices {
            if sequence == changed {
                let offset = offset.as_ref()?;

                integers.extend(elements.iter().map(|index| index.clone().plus(offset, &(-1).into())));
            }
        }

        let before = self
            .with_sequences(&|sequence, index| (sequence == changed && index.names(position)).then(|| base.clone()));

        Some((before, integers))
    }

    /// Returns the sequence before other values replaced some elements, and the indices of those elements.
    fn changed_elements(&self) -> Option<(Self, Vec<IndexSum>)> {
        match self.kind() {
            K::Updated { sequence, index, .. } => Some((sequence.as_ref().clone(), vec![IndexSum::of(index)])),
            K::Constructed(base, elements) => {
                let indices = elements.iter().map(|(part, _)| match part {
                    StorageProjection::ElementFromStart(index) => Some(IndexSum::constant(index.raw())),
                    _ => None,
                });

                Some((base.as_ref().clone(), indices.collect::<Option<_>>()?))
            }
            _ => None,
        }
    }

    /// Returns the condition with the elements that positions select taken from other sequences, where `replace` returns
    /// one for a sequence and an index.
    pub(crate) fn with_sequences(&self, replace: &impl Fn(&Self, &Self) -> Option<Self>) -> Self {
        if !self.names_position() {
            return self.clone();
        }

        match self.kind() {
            K::Element(sequence, index) if index.names_position() => replace(sequence, index)
                .unwrap_or_else(|| sequence.with_sequences(replace))
                .element(index.with_sequences(replace)),
            _ => self.map_children(|child| child.with_sequences(replace)),
        }
    }

    fn highest_level(&self) -> u32 {
        if !self.names_position() {
            return 0;
        }

        let own = match self.kind() {
            K::Every { position, .. } => position.level,
            _ => 0,
        };

        self.children().map(Self::highest_level).fold(own, u32::max)
    }

    /// Returns what each index of an element adds to a position.
    fn index_offsets(&self, position: ConditionPosition) -> Vec<IndexSum> {
        let mut found = Vec::new();

        self.visit_position_indices(position, &mut |_, index| found.extend(IndexSum::of(index).around(position)));

        found
    }

    /// Visits the sequence and the index of each element whose index depends on a position.
    pub(in crate::execution_guarantees) fn visit_position_indices(
        &self,
        position: ConditionPosition,
        visit: &mut impl FnMut(&Self, &Self),
    ) {
        if !self.names_position() {
            return;
        }

        match self.kind() {
            K::Every { position: own, .. } if *own == position => return,
            K::Element(sequence, index) if index.names(position) => visit(sequence, index),
            _ => {}
        }

        for child in self.children() {
            child.visit_position_indices(position, visit);
        }
    }

    /// Whether the condition uses a position for something else than the index of an element.
    pub(in crate::execution_guarantees) fn uses_position_itself(&self, position: ConditionPosition) -> bool {
        self.names_position()
            && match self.kind() {
                K::Position(named) => *named == position,
                K::Every { position: own, .. } if *own == position => false,
                K::Element(sequence, index) if IndexSum::of(index).around(position).is_some() => {
                    sequence.uses_position_itself(position)
                }
                _ => self.children().any(|child| child.uses_position_itself(position)),
            }
    }

    /// Returns the condition for the integer `value` in place of a position.
    pub(in crate::execution_guarantees) fn at_position(&self, position: ConditionPosition, value: &IndexSum) -> Self {
        if !self.names_position() {
            return self.clone();
        }

        // Two ways to write one index would name two elements.
        let index = |index: &Self| {
            if !index.names(position) {
                return index.clone();
            }

            let sum = IndexSum::of(index);

            let constant = IndexSum::constant(sum.constant);

            sum.values
                .iter()
                .fold(constant, |total, (part, count)| {
                    let part = match part.kind() {
                        K::Position(named) if *named == position => value.clone(),
                        _ => IndexSum::of(&part.at_position(position, value)),
                    };

                    total.plus(&part, count)
                })
                .index(position.ty)
        };

        match self.kind() {
            K::Position(named) if *named == position => value.index(position.ty),
            K::Every { position: own, .. } if *own == position => self.clone(),
            K::Element(sequence, at) => sequence.at_position(position, value).element(index(at)),
            K::Slice { sequence, start, end } if self.names(position) => {
                let [start, end] = [start, end].map(|bound| bound.as_deref().map(index));

                sequence.at_position(position, value).slice(start, end)
            }
            _ => self.map_children(|child| child.at_position(position, value)),
        }
    }
}

impl ConditionPosition {
    /// Returns the bounds and the condition for later integers, so that no bound subtracts from an index. A program that
    /// calculates the bounds can't do that when there are no elements.
    pub(crate) fn without_subtraction(
        self,
        start: &ExecutionCondition,
        end: &ExecutionCondition,
        condition: &ExecutionCondition,
    ) -> (ExecutionCondition, ExecutionCondition, ExecutionCondition) {
        let bounds = [start, end].map(IndexSum::of);

        let missing = bounds.iter().fold(IndexSum::default(), |missing, bound| bound.missing(missing));

        if missing == IndexSum::default() || condition.index_offsets(self).is_empty() {
            return (start.clone(), end.clone(), condition.clone());
        }

        let earlier = IndexSum::of(&ExecutionCondition::new(K::Position(self))).plus(&missing, &(-1).into());

        let [start, end] = bounds.map(|bound| bound.plus(&missing, &1.into()).index(self.ty));

        (start, end, condition.at_position(self, &earlier))
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundOperator::{Less, LessEqual};
    use bray_symbols::SymbolOrdinal;

    use super::super::super::{ExecutionCondition as C, ExecutionConditionKind as K};
    use crate::ValueName;
    use crate::test_support::error_type;

    fn input(ordinal: u32) -> C {
        C::new(K::Input(ValueName::argument(SymbolOrdinal::new(ordinal))))
    }

    fn index(value: i32) -> C {
        C::integer_literal(error_type(), value.into())
    }

    fn sum(left: C, right: C) -> C {
        C::operation(bray_bound_tree::BoundOperator::Add, vec![left, right])
    }

    fn every(start: C, end: C, condition: impl FnOnce(C) -> C) -> C {
        every_named(9, start, end, condition)
    }

    fn every_named(name: u32, start: C, end: C, condition: impl FnOnce(C) -> C) -> C {
        let variable = input(name);

        C::every(&variable, error_type(), start, end, &condition(variable.clone()))
    }

    #[test]
    fn conditions_about_the_same_elements_are_one_term() {
        let positive = |index| C::operation(Less, vec![input(1), input(0).element(index)]);

        let whole = every(input(2), input(3), positive);

        let shifted = every(sum(input(2), index(1)), sum(input(3), index(1)), |position| {
            positive(C::operation(bray_bound_tree::BoundOperator::Subtract, vec![position, index(1)]))
        });

        assert_eq!(whole, shifted);

        let slice = input(0).slice(Some(input(2)), Some(input(3)));

        let through_slice = every(index(0), input(4), |position| {
            C::operation(Less, vec![input(1), slice.element(position)])
        });

        assert_eq!(through_slice, every(input(2), sum(input(2), input(4)), positive));
    }

    #[test]
    fn conditions_without_elements_or_positions_are_simpler() {
        let holds = |position: C| C::operation(LessEqual, vec![input(0).element(position), input(1)]);

        assert_eq!(every(index(3), index(3), holds), C::boolean(true));
        assert_eq!(every(input(2), input(2), holds), C::boolean(true));
        assert_eq!(every(index(0), input(2), |_| C::boolean(true)), C::boolean(true));

        let constant = C::operation(Less, vec![input(0), input(1)]);
        let is_empty = C::operation(LessEqual, vec![input(2), index(0)]);

        assert_eq!(
            every(index(0), input(2), |_| constant.clone()),
            C::operation(bray_bound_tree::BoundOperator::LogicalOr, vec![is_empty, constant])
        );
    }

    #[test]
    fn nested_positions_stay_apart() {
        let nested = every_named(8, index(0), input(1), |row| {
            every(index(0), input(2), |column| {
                C::operation(Less, vec![input(0).element(row).element(column), input(3)])
            })
        });

        let K::Every { position, condition, .. } = nested.kind() else {
            panic!("a condition about rows is about each of them: {nested:?}");
        };

        let row = condition.at_position(*position, &super::IndexSum::of(&input(4)));

        assert_eq!(
            row,
            every(index(0), input(2), |column| C::operation(
                Less,
                vec![input(0).element(input(4)).element(column), input(3)]
            ))
        );
    }
}
