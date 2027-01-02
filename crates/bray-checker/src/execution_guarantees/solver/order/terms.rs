use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use hashbrown::HashSet;
use num_bigint::BigInt;

use super::super::super::{ExecutionCondition, ExecutionConditionKind as K};
use super::super::interned::Interned;
use super::super::range::{Range, operation_range};
use super::super::types::{ValueTypes, literal_integer};
use super::differences::Differences;
use super::names::NameLevels;

/// An integer, or another value that can only be compared. It is a sum and a constant.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::execution_guarantees::solver) struct Term {
    pub(in crate::execution_guarantees::solver) sum: usize,
    pub(in crate::execution_guarantees::solver) constant: BigInt,
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) enum Part {
    Value(ExecutionCondition),
    Operation(BoundOperator, Vec<Term>),
    /// The opposite of the difference of a group. No condition speaks of it.
    Opposite(usize),
}

/// The parts of a sum and how often each one occurs.
pub(super) type Sum = Vec<(usize, BigInt)>;

pub(in crate::execution_guarantees::solver) struct Terms {
    pub(super) parts: Interned<Part>,
    /// What each value's type says about it.
    pub(super) ranges: Vec<Option<Range>>,
    /// The first sum is empty. It stands for the number zero.
    pub(in crate::execution_guarantees::solver) sums: Interned<Sum>,
    pub(super) levels: Vec<usize>,
    pub(super) differences: Differences,
    names: Arc<NameLevels>,
}

impl Terms {
    pub(in crate::execution_guarantees::solver) fn new(names: Arc<NameLevels>) -> Self {
        let mut terms = Self {
            parts: Interned::new(),
            ranges: Vec::new(),
            sums: Interned::new(),
            levels: Vec::new(),
            differences: Differences::default(),
            names,
        };

        terms.sum(BTreeMap::new());

        terms
    }

    pub(in crate::execution_guarantees::solver) fn mark(&self) -> [usize; 2] {
        [self.parts.len(), self.sums.len()]
    }

    pub(in crate::execution_guarantees::solver) fn undo(&mut self, [parts, sums]: [usize; 2]) {
        self.parts.truncate(parts);
        self.ranges.truncate(parts);
        self.differences.truncate(&self.sums, sums);
        self.sums.truncate(sums);
        self.levels.truncate(sums);
    }

    fn sum(&mut self, parts: BTreeMap<usize, BigInt>) -> usize {
        let sum = parts.into_iter().filter(|(_, factor)| *factor != BigInt::ZERO).collect::<Sum>();

        if let Some(id) = self.sums.get(&sum) {
            return id;
        }

        let single = matches!(sum.as_slice(), [(_, factor)] if *factor == BigInt::from(1));

        let level = if single {
            match &self.parts.keys()[sum[0].0] {
                Part::Value(value) => self.names.of(value),
                Part::Operation(_, operands) => {
                    1 + operands.iter().map(|operand| self.levels[operand.sum]).max().unwrap_or(0)
                }
                Part::Opposite(_) => unreachable!("an opposite is added together with its sum"),
            }
        } else {
            let parts = sum.iter().map(|(part, _)| *part).collect::<Vec<_>>();

            // Each part of a sum is a value of its own.
            parts
                .into_iter()
                .map(|part| {
                    let part = self.part(part);

                    self.levels[part] + 1
                })
                .max()
                .unwrap_or(0)
        };

        let (id, _) = self.sums.insert(sum);

        self.levels.push(level);

        for group in self.differences.add_last(&self.sums) {
            let (part, _) = self.parts.insert(Part::Opposite(group));

            self.ranges.push(None);
            self.sums.insert(vec![(part, BigInt::from(1))]);
            self.levels.push(0);
            self.differences.add_opposite(group);
        }

        id
    }

    /// The sum that is only one part.
    pub(super) fn single(&self, part: usize) -> usize {
        self.sums
            .get(&vec![(part, BigInt::from(1))])
            .expect("each part of a sum is a value of its own")
    }

    fn part(&mut self, part: usize) -> usize {
        self.sum(BTreeMap::from([(part, BigInt::from(1))]))
    }

    pub(in crate::execution_guarantees::solver) fn constant(constant: BigInt) -> Term {
        Term { sum: 0, constant }
    }

    pub(in crate::execution_guarantees::solver) fn operation(
        &mut self,
        operator: BoundOperator,
        mut operands: Vec<Term>,
    ) -> Term {
        if operator == BoundOperator::Multiply {
            operands.sort_unstable();
        }

        // An operation on constants is a constant itself.
        if operands.iter().all(|operand| operand.sum == 0) {
            let constants = operands
                .iter()
                .map(|operand| Range::new(operand.constant.clone(), operand.constant.clone()))
                .collect::<Vec<_>>();

            if let Some(Range { minimum: Some(result), maximum: Some(largest) }) = operation_range(operator, &constants)
                && result == largest
            {
                return Self::constant(result);
            }
        }

        let (part, new) = self.parts.insert(Part::Operation(operator, operands));

        if new {
            self.ranges.push(None);
        }

        Term { sum: self.part(part), constant: BigInt::ZERO }
    }

    fn add(&mut self, left: &Term, right: &Term, factor: i8) -> Term {
        let mut parts = self.sums.keys()[left.sum].iter().cloned().collect::<BTreeMap<_, _>>();

        for (part, count) in &self.sums.keys()[right.sum] {
            *parts.entry(*part).or_default() += count * factor;
        }

        Term {
            sum: self.sum(parts),
            constant: &left.constant + &right.constant * factor,
        }
    }

    /// The operands when this sum is only the result of one operation.
    pub(in crate::execution_guarantees::solver) fn operands(
        &self,
        sum: usize,
        operator: BoundOperator,
    ) -> Option<[Term; 2]> {
        let [(part, factor)] = self.sums.keys()[sum].as_slice() else {
            return None;
        };

        let Part::Operation(other, operands) = &self.parts.keys()[*part] else {
            return None;
        };

        (*factor == BigInt::from(1) && *other == operator)
            .then(|| operands.clone().try_into().ok())
            .flatten()
    }

    /// Returns the operations with these operators in a term, also those inside other operations.
    pub(in crate::execution_guarantees::solver) fn operations_in(
        &self,
        term: &Term,
        operators: &[BoundOperator],
    ) -> Vec<(BoundOperator, Vec<Term>)> {
        let mut found = Vec::new();
        let mut pending = vec![term.sum];
        let mut seen = HashSet::new();

        while let Some(sum) = pending.pop() {
            if !seen.insert(sum) {
                continue;
            }

            for (part, _) in &self.sums.keys()[sum] {
                if let Part::Operation(operator, operands) = &self.parts.keys()[*part] {
                    pending.extend(operands.iter().map(|operand| operand.sum));

                    if operators.contains(operator) {
                        found.push((*operator, operands.clone()));
                    }
                }
            }
        }

        found
    }

    /// How many operations lie above each other in a value.
    pub(super) fn level(&mut self, value: &ExecutionCondition, types: &ValueTypes) -> usize {
        let term = self.term(value, types);

        self.levels[term.sum]
    }

    pub(in crate::execution_guarantees::solver) fn term(
        &mut self,
        value: &ExecutionCondition,
        types: &ValueTypes,
    ) -> Term {
        let value = value.computed_value();

        match value.kind() {
            K::Literal(literal) if let Some(integer) = literal_integer(literal) => Self::constant(integer),
            K::Operation(operator, operands) if types.is_integer(value) => {
                let operands = operands.iter().map(|operand| self.term(operand, types)).collect::<Vec<_>>();

                match (operator, operands.as_slice()) {
                    (BoundOperator::Add, [operand]) => operand.clone(),
                    (BoundOperator::Subtract, [operand]) => self.add(&Self::constant(BigInt::ZERO), operand, -1),
                    (BoundOperator::Add, [left, right]) => self.add(left, right, 1),
                    (BoundOperator::Subtract, [left, right]) => self.add(left, right, -1),
                    (BoundOperator::Multiply, [one, operand] | [operand, one]) if *one == Self::constant(1.into()) => {
                        operand.clone()
                    }
                    (BoundOperator::BitwiseNot, _) => {
                        let range = types.operation_range(value);
                        let result = self.operation(*operator, operands);

                        match range.map(|range| (&range.minimum, &range.maximum)) {
                            // An unsigned type has no sign bit that could change.
                            Some((Some(minimum), Some(maximum))) if *minimum == BigInt::ZERO => {
                                self.operation(BoundOperator::BitwiseAnd, vec![result, Self::constant(maximum.clone())])
                            }
                            Some(_) => result,
                            None => self.value(value, None),
                        }
                    }
                    _ => self.operation(*operator, operands),
                }
            }
            _ => self.value(value, types.range(value)),
        }
    }

    fn value(&mut self, value: &ExecutionCondition, range: Option<&Range>) -> Term {
        // The table outlives the question.
        let (part, new) = self.parts.insert(Part::Value(value.clone()));

        if new {
            self.ranges.push(range.cloned());
        }

        Term { sum: self.part(part), constant: BigInt::ZERO }
    }
}
