use std::collections::HashSet;

use bray_bound_tree::BoundOperator;
use num_bigint::BigInt;

use super::super::super::{ExecutionCondition, ExecutionConditionKind as K};
use super::super::order::{Comparison, Term, Terms};
use super::model::{Graph, Literal, Node, TRUE, UNKNOWN};
use super::propagation::is_same_call;

impl Graph {
    pub(super) fn literal(&mut self, condition: &ExecutionCondition) -> Literal {
        if let Some(id) = self.conditions.get(condition) {
            return self.literals[id];
        }

        let literal = self.new_literal(condition);

        let (id, _) = self.conditions.insert(condition.clone());

        self.literals.push(literal);

        let arguments = self.arguments_of(condition);

        if arguments.iter().any(|value| self.replacements.contains_key(value)) {
            self.outdated.push(id);
        }

        for value in arguments {
            self.uses.entry(value.clone()).or_default().push(id);

            // A boolean argument equals `true` or `false` as soon as the facts decide it.
            if self.types.is_boolean(&value) && !matches!(value.kind(), K::Boolean(_)) {
                for constant in [true, false] {
                    self.equal(&value, &ExecutionCondition::boolean(constant));
                }
            }
        }

        literal
    }

    /// The values that only equal values can replace. The sides of integer comparisons and the booleans of a formula
    /// have rules of their own, except inside of a condition that is known as a whole.
    pub(super) fn arguments_of(&self, condition: &ExecutionCondition) -> Vec<ExecutionCondition> {
        let mut arguments = Vec::new();
        let mut visited = HashSet::new();

        let is_value = !matches!(condition.kind(), K::ValueAlias(..)) && !self.types.is_boolean(condition);
        let mut pending = vec![(condition, is_value, false)];

        while let Some((value, is_argument, is_whole)) = pending.pop() {
            if !visited.insert((value.address(), is_argument, is_whole)) {
                continue;
            }

            // Only its parts can be equal to other values.
            if is_argument && !value.names_position() {
                arguments.push(value.clone());
            }

            let is_whole = is_whole || matches!(value.kind(), K::Trusted(_) | K::Entry { .. });

            let has_arguments = is_argument
                || match value.kind() {
                    K::Operation(operator, _) => {
                        super::super::types::is_arithmetic(*operator) && !self.types.is_boolean(value)
                    }
                    K::ValueAlias(..) | K::Trusted(_) | K::Entry { .. } => false,
                    _ => true,
                };

            for child in value.children() {
                if has_arguments {
                    pending.push((child, true, is_whole));
                } else if !self.types.is_boolean(child) {
                    pending.push((child, is_whole || !self.types.is_integer(child), is_whole));
                } else if is_whole {
                    pending.push((child, false, true));
                }
            }
        }

        arguments
    }

    /// The condition with the simplest equal values. A boolean in a trusted condition needs trusted evidence,
    /// so a known one stays what it is.
    pub(super) fn rewritten(&self, condition: &ExecutionCondition) -> ExecutionCondition {
        match condition.kind() {
            K::Trusted(_)
            | K::Operation(BoundOperator::LogicalNot | BoundOperator::LogicalAnd | BoundOperator::LogicalOr, _) => {
                condition.map_children(|part| self.rewritten(part))
            }
            _ if self.types.is_boolean(condition) && self.replacements.contains_key(condition) => condition.clone(),
            _ => condition.with_equalities(&self.replacements),
        }
    }

    fn new_literal(&mut self, condition: &ExecutionCondition) -> Literal {
        match condition.kind() {
            K::Boolean(value) => Literal { holds: *value, ..TRUE },
            K::Borrowed(value) | K::Observation { contents: value, .. } => self.literal(value),
            K::Entry { condition: value, captured } => {
                let part = self.literal(value);

                if *captured && !value.contains_trusted() && !value.observes_live(None) {
                    part
                } else {
                    self.add(Node::Entry(condition.clone(), part))
                }
            }
            K::Trusted(value) => {
                let part = self.literal(value);

                if condition.contains_unknown() {
                    UNKNOWN
                } else {
                    self.add(Node::Trusted(condition.clone(), part))
                }
            }
            K::Operation(BoundOperator::LogicalNot, operands) => !self.literal(&operands[0]),
            K::Operation(BoundOperator::LogicalAnd | BoundOperator::BitwiseAnd, operands) => {
                let parts = operands.iter().map(|operand| self.literal(operand)).collect();

                self.all(parts)
            }
            K::Operation(BoundOperator::LogicalOr | BoundOperator::BitwiseOr, operands) => {
                let parts = operands.iter().map(|operand| self.literal(operand)).collect::<Vec<_>>();

                self.any(parts)
            }
            _ if condition.contains_unknown() => UNKNOWN,
            K::ValueAlias(left, right) => self.equal(left, right),
            K::Operation(BoundOperator::Equal, operands) => self.compare_equal(&operands[0], &operands[1]),
            K::Operation(BoundOperator::NotEqual, operands) => !self.compare_equal(&operands[0], &operands[1]),
            K::Operation(BoundOperator::Less, operands) => self.compare(&operands[0], &operands[1], true),
            K::Operation(BoundOperator::LessEqual, operands) => self.compare(&operands[0], &operands[1], false),
            K::Operation(BoundOperator::Greater, operands) => self.compare(&operands[1], &operands[0], true),
            K::Operation(BoundOperator::GreaterEqual, operands) => self.compare(&operands[1], &operands[0], false),
            K::VariantTest(variant, value) => self.add(Node::Variant(*variant, value.as_ref().clone())),
            _ => {
                self.add_calls(condition);

                self.add(Node::Value(condition.clone()))
            }
        }
    }

    pub(super) fn add_calls(&mut self, condition: &ExecutionCondition) {
        for call in condition.observations() {
            if !is_same_call(call, call) || call.names_position() {
                continue;
            }

            let (id, new) = self.calls.insert(call.clone());

            if !new {
                continue;
            }

            let others = self.calls.keys()[..id]
                .iter()
                .filter(|other| is_same_call(call, other))
                .cloned()
                .collect::<Vec<_>>();

            if !others.is_empty() {
                self.add_arguments(call);
            }

            for other in others {
                self.add_arguments(&other);
            }
        }
    }

    fn add_arguments(&mut self, condition: &ExecutionCondition) {
        // References to equal integers are still different references.
        let values = condition
            .observations()
            .skip(1)
            .filter(|argument| !argument.is_reference() && std::ptr::eq(*argument, argument.computed_value()));

        for argument in values.filter(|argument| self.types.is_integer(argument)) {
            let term = self.terms.term(argument, &self.types);

            let (_, new) = self.arguments.insert((argument.clone(), term));

            if new {
                self.compared = false;
            }
        }
    }

    /// What `left == right` states. Only a copy of a real or complex number is sure to be the same value.
    fn compare_equal(&mut self, left: &ExecutionCondition, right: &ExecutionCondition) -> Literal {
        if self.types.is_floating(left) || self.types.is_floating(right) {
            self.in_both_orders(left, right)
        } else {
            self.equal(left, right)
        }
    }

    fn in_both_orders(&mut self, left: &ExecutionCondition, right: &ExecutionCondition) -> Literal {
        let parts = vec![
            self.compare(left, right, false),
            self.compare(right, left, false),
        ];

        self.all(parts)
    }

    /// Returns the condition that two values are the same.
    pub(super) fn equal(&mut self, left: &ExecutionCondition, right: &ExecutionCondition) -> Literal {
        if left.computed_value() == right.computed_value() {
            return TRUE;
        }

        if let (Some(left), Some(right)) = (left.known_presence(), right.known_presence())
            && left != right
        {
            return !TRUE;
        }

        let part = if self.types.is_integer(left) || self.types.is_integer(right) {
            Some(self.in_both_orders(left, right))
        } else if self.types.is_boolean(left) || self.types.is_boolean(right) {
            let (left, right) = (self.literal(left), self.literal(right));

            Some(self.add(Node::Same([left, right])))
        } else {
            None
        };

        let (first, second) = if left < right {
            (left, right)
        } else {
            (right, left)
        };

        let equal = self.add(Node::Equal([first.clone(), second.clone()], part));

        // Equal values have the same variant.
        for (value, other) in [(left, right), (right, left)] {
            if let Some(variant) = other.known_variant() {
                let same = self.literal(&value.clone().matches_variant(variant));
                let implied = self.any([!equal, same]);

                self.establish(implied);
            }
        }

        equal
    }

    fn compare(&mut self, left: &ExecutionCondition, right: &ExecutionCondition, strict: bool) -> Literal {
        self.add_calls(left);
        self.add_calls(right);

        let integer = self.types.is_integer(left) || self.types.is_integer(right);

        let (left, right) = (self.terms.term(left, &self.types), self.terms.term(right, &self.types));

        if integer {
            self.add_products(&left, &right, strict);
            self.add_quotients(&left);
            self.add_quotients(&right);
        }

        self.comparison(&left, &right, strict, integer)
    }

    /// A quotient of a value that isn't negative is at most that value, and less than it when the value is positive and
    /// the divisor is at least 2. A shift to the right by `k` divides by 2 to the power `k`.
    fn add_quotients(&mut self, term: &Term) {
        let operations = self
            .terms
            .operations_in(term, &[BoundOperator::Divide, BoundOperator::ShiftRight]);

        for (operator, operands) in operations {
            let [value, divisor] = <[Term; 2]>::try_from(operands.clone())
                .unwrap_or_else(|operands| panic!("a division or shift has two operands, found {}", operands.len()));

            let quotient = self.terms.operation(operator, operands);

            if operator == BoundOperator::Divide {
                self.add_reduced_quotient(&quotient, &value, &divisor);
                self.relate_quotients(&quotient, &value, &divisor);
            }

            // The smallest divisor, and the smallest one that makes the quotient smaller.
            let (some, smaller) = if operator == BoundOperator::Divide {
                (1, 2)
            } else {
                (0, 1)
            };

            for (least, limit, strict) in [(0, some, false), (1, smaller, true)] {
                let conditions = [
                    self.comparison(&Terms::constant(least.into()), &value, false, true),
                    self.comparison(&Terms::constant(limit.into()), &divisor, false, true),
                ];

                let smaller = self.comparison(&quotient, &value, strict, true);
                let rule = self.any(conditions.map(|condition| !condition).into_iter().chain([smaller]));

                self.establish(rule);
            }
        }
    }

    /// `(a + c) / c` is the same as `a / c + 1` when `a` isn't negative and `c` is a constant of at least 1. So each
    /// quotient equals the one whose dividend adds less than `c` to its values, plus a constant.
    fn add_reduced_quotient(&mut self, quotient: &Term, value: &Term, divisor: &Term) {
        let zero = Terms::constant(BigInt::ZERO);

        if divisor.sum != zero.sum || divisor.constant <= zero.constant {
            return;
        }

        let step = &divisor.constant;

        let reduced = Term {
            sum: value.sum,
            constant: (&value.constant % step + step) % step,
        };

        let steps = (&value.constant - &reduced.constant) / step;

        if steps == zero.constant {
            return;
        }

        // The rule applies step by step, and the smaller dividend is the last one that has to satisfy it.
        let least = value.min(&reduced).clone();
        let rest = self.terms.operation(BoundOperator::Divide, vec![reduced, divisor.clone()]);
        let expected = Term { sum: rest.sum, constant: steps };

        let equal = [
            self.comparison(quotient, &expected, false, true),
            self.comparison(&expected, quotient, false, true),
        ];

        let equal = self.all(equal.into());
        let applies = self.comparison(&zero, &least, false, true);
        let rule = self.any([!applies, equal]);

        self.establish(rule);
    }

    /// The same rule for two values that the facts relate: where `x == y + c` and `y` isn't negative, `x / c` is the same
    /// as `y / c + 1`.
    fn relate_quotients(&mut self, quotient: &Term, value: &Term, divisor: &Term) {
        if divisor.sum != Terms::constant(BigInt::ZERO).sum || divisor.constant < BigInt::from(1) {
            return;
        }

        let divided = [value.clone(), divisor.clone(), quotient.clone()];

        if self.quotients.contains(&divided) {
            return;
        }

        let others = self
            .quotients
            .iter()
            .filter(|[_, other, _]| other == divisor)
            .cloned()
            .collect::<Vec<_>>();

        self.quotients.push(divided.clone());

        let shifted = |term: &Term, by: &BigInt| Term { sum: term.sum, constant: &term.constant + by };

        for other in &others {
            for ([greater, _, more], [lesser, _, less]) in [(&divided, other), (other, &divided)] {
                let raised = shifted(lesser, &divisor.constant);
                let next = shifted(less, &1.into());

                let conditions = [
                    self.comparison(&Terms::constant(BigInt::ZERO), lesser, false, true),
                    self.comparison(greater, &raised, false, true),
                    self.comparison(&raised, greater, false, true),
                ];

                let equal = [
                    self.comparison(more, &next, false, true),
                    self.comparison(&next, more, false, true),
                ];

                let equal = self.all(equal.into());
                let rule = self.any(conditions.map(|condition| !condition).into_iter().chain([equal]));

                self.establish(rule);
            }
        }
    }

    fn comparison(&mut self, left: &Term, right: &Term, strict: bool, integer: bool) -> Literal {
        let (comparison, opposite) = Comparison::new(left, right, strict, integer);

        if let Some(holds) = comparison.constant() {
            return Literal { holds: holds != opposite, ..TRUE };
        }

        Literal {
            holds: !opposite,
            ..self.add(Node::Comparison(comparison))
        }
    }

    /// `x * y <= z` means the same as `y == 0 || x <= z / y` when none of them is negative.
    fn add_products(&mut self, left: &Term, right: &Term, strict: bool) {
        let shifted = |term: &Term, by: BigInt| Term { sum: term.sum, constant: &term.constant + by };
        let one = BigInt::from(i32::from(strict));

        // `left + one <= right`, and its opposite `right + 1 - one <= left`.
        for (lower, upper) in [
            (left, shifted(right, -&one)),
            (right, shifted(left, one - 1)),
        ] {
            if let Some([x, y]) = self.terms.operands(lower.sum, BoundOperator::Multiply) {
                let limit = shifted(&upper, -&lower.constant);

                self.add_product(&x, &y, &limit);
                self.add_product(&y, &x, &limit);
            }

            if let Some([z, y]) = self.terms.operands(upper.sum, BoundOperator::Divide) {
                self.add_product(&shifted(lower, -&upper.constant), &y, &z);
            }
        }
    }

    fn add_product(&mut self, x: &Term, y: &Term, z: &Term) {
        let zero = Terms::constant(BigInt::ZERO);
        let positive = [x, y, z].map(|term| self.comparison(&zero, term, false, true));
        let product = self.terms.operation(BoundOperator::Multiply, vec![x.clone(), y.clone()]);
        let quotient = self.terms.operation(BoundOperator::Divide, vec![z.clone(), y.clone()]);
        let product = self.comparison(&product, z, false, true);

        let parts = [
            self.comparison(y, &zero, false, true),
            self.comparison(x, &quotient, false, true),
        ];

        let meaning = self.any(parts);
        let same = self.add(Node::Same([product, meaning]));
        let rule = self.any(positive.map(|part| !part).into_iter().chain([same]));

        self.establish(rule);
    }
}
