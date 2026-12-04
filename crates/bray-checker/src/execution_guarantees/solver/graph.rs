use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use bray_symbols::UnionVariantSymbolId;
use hashbrown::HashMap;
use num_bigint::BigInt;

use super::super::{EqualValues, ExecutionCondition, ExecutionConditionKind as K};
use super::interned::Interned;
use super::order::{Comparison, Limits, Term, Terms};
use super::range::Range;
use super::types::ValueTypes;

type Fact = (ExecutionCondition, bool);
type Equalities = Vec<(ExecutionCondition, ExecutionCondition)>;

/// A node, or its opposite.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Literal {
    node: usize,
    holds: bool,
}

impl std::ops::Not for Literal {
    type Output = Self;

    fn not(self) -> Self { Self { holds: !self.holds, ..self } }
}

const TRUE: Literal = Literal { node: 0, holds: true };
const UNKNOWN: Literal = Literal { node: 1, holds: true };

#[derive(Clone, Eq, Hash, PartialEq)]
enum Node {
    True,
    /// Nothing decides a condition with an unknown part.
    Unknown,
    /// A condition that the rules don't look into.
    Value(ExecutionCondition),
    Equal(ExecutionCondition, ExecutionCondition),
    Variant(UnionVariantSymbolId, ExecutionCondition),
    Comparison(Comparison),
    /// A condition that only trusted evidence establishes.
    Trusted(ExecutionCondition, Literal),
    /// An entry condition that can have changed. It still says what the condition was.
    Entry(ExecutionCondition, Literal),
    All(Vec<Literal>),
    Same([Literal; 2]),
}

impl Node {
    fn parts(&self) -> &[Literal] {
        match self {
            Self::Trusted(_, part) | Self::Entry(_, part) => std::slice::from_ref(part),
            Self::All(parts) => parts,
            Self::Same(parts) => parts,
            _ => &[],
        }
    }
}

/// What a question added to the graph, so that it can be removed again.
struct Mark {
    trail: usize,
    nodes: usize,
    conditions: usize,
    equalities: usize,
    calls: usize,
    arguments: usize,
    terms: [usize; 2],
    compared: Option<Arc<Equalities>>,
    replacements: Arc<EqualValues>,
    replaced: Replaced,
}

/// The equalities that the current replacements use.
type Replaced = (usize, Option<Arc<Equalities>>);

/// The conditions that hold at one point, and everything that follows from them.
pub(super) struct Graph {
    facts: Vec<Fact>,
    types: Arc<ValueTypes>,
    nodes: Interned<Node>,
    truth: Vec<Option<bool>>,
    /// The nodes that contain each node.
    parents: Vec<Vec<usize>>,
    /// Nodes in the order in which they were decided.
    trail: Vec<usize>,
    /// The first node of the trail whose consequences are missing.
    next: usize,
    conditions: Interned<ExecutionCondition>,
    literals: Vec<Literal>,
    equalities: Vec<(Literal, ExecutionCondition, ExecutionCondition)>,
    /// Calls and operations whose results are equal when their operands are.
    calls: Interned<ExecutionCondition>,
    /// The integers inside them, as soon as two calls differ in nothing else.
    arguments: Interned<(ExecutionCondition, Term)>,
    replacements: Arc<EqualValues>,
    replaced: Replaced,
    terms: Terms,
    /// Integers that the comparisons make equal. Missing when a comparison or an argument is new.
    compared: Option<Arc<Equalities>>,
    contradiction: bool,
    /// Follows from an assumption, which is no evidence for a trusted condition.
    assumed: bool,
}

impl Graph {
    pub(super) fn new(facts: Vec<Fact>, types: Arc<ValueTypes>) -> Self {
        let mut graph = Self {
            facts, types, nodes: Interned::new(), truth: Vec::new(), parents: Vec::new(), trail: Vec::new(), next: 0,
            conditions: Interned::new(), literals: Vec::new(), equalities: Vec::new(), calls: Interned::new(),
            arguments: Interned::new(),
            replacements: Arc::default(), replaced: Replaced::default(), terms: Terms::new(), compared: None, contradiction: false, assumed: false,
        };

        graph.add(Node::True);
        graph.add(Node::Unknown);
        graph.establish(TRUE);

        for index in 0..graph.facts.len() {
            let (condition, holds) = graph.facts[index].clone();

            graph.assume(&condition, holds);
        }

        graph.conclude();

        graph
    }

    pub(super) fn contradicts(&self) -> bool { self.contradiction }

    /// Every decided condition that the facts mention.
    pub(super) fn known(&self) -> impl Iterator<Item = (&ExecutionCondition, bool)> {
        self.conditions.keys().iter().zip(&self.literals)
            .filter_map(|(condition, literal)| Some((condition, self.value(*literal)?)))
    }

    pub(super) fn decide(&mut self, goal: &ExecutionCondition) -> Option<bool> {
        if self.contradiction { return self.stated(goal); }

        if let Some(answer) = self.conditions.get(goal).and_then(|id| self.value(self.literals[id])) { return Some(answer); }

        let start = self.mark();
        let literal = self.literal(goal);

        self.replace_in(start.conditions);
        self.conclude();

        let mut answer = if self.contradiction { self.stated(goal) } else { self.value(literal) };

        if answer.is_none() && !self.contradiction && !self.is_alone(literal.node, None) {
            answer = [true, false].into_iter().find(|value| {
                let before = self.mark();

                self.assumed = true;
                self.establish(if *value { !literal } else { literal });
                self.conclude();

                let contradicts = self.contradiction;

                self.undo(before);

                contradicts
            });
        }

        self.undo(start);

        answer
    }

    /// The integers that a value can be, or nothing when the facts contradict each other.
    pub(super) fn range(&mut self, value: &ExecutionCondition) -> Option<Range> {
        let start = self.mark();

        self.add_calls(value);
        self.conclude();

        let term = self.terms.term(&self.replacements.rewrite(value).as_ref().unwrap_or(value), &self.types);
        let range = if self.contradiction { None } else { self.limits().map(|mut limits| limits.range(&term)) };

        self.undo(start);

        range
    }

    /// Whether no condition outside of `parent` depends on this one.
    fn is_alone(&self, node: usize, parent: Option<usize>) -> bool {
        let parts = |parts: &[Literal]| parts.iter()
            .all(|part| self.truth[part.node].is_some() || self.is_alone(part.node, Some(node)));

        self.parents[node] == parent.as_slice() && match &self.nodes.keys()[node] {
            Node::All(operands) => parts(operands),
            Node::Same(operands) => parts(operands),
            Node::Unknown | Node::Value(_) | Node::Trusted(..) | Node::Entry(..) => true,
            Node::Variant(_, value) => self.nodes.keys().iter().zip(&self.parents)
                .all(|(node, parents)| parents.is_empty() || !matches!(node, Node::Variant(_, other) if other == value)),
            _ => false,
        }
    }

    /// Contradicting facts prove everything. Then only a fact itself is an answer.
    fn stated(&self, goal: &ExecutionCondition) -> Option<bool> {
        self.facts.iter().find(|(condition, _)| condition == goal).map(|(_, holds)| *holds)
    }

    fn mark(&self) -> Mark {
        Mark {
            trail: self.trail.len(),
            nodes: self.nodes.len(),
            conditions: self.conditions.len(),
            equalities: self.equalities.len(),
            calls: self.calls.len(),
            arguments: self.arguments.len(),
            terms: self.terms.mark(),
            compared: self.compared.clone(),
            replacements: Arc::clone(&self.replacements),
            replaced: self.replaced.clone(),
        }
    }

    fn undo(&mut self, mark: Mark) {
        for node in self.trail.drain(mark.trail..) { self.truth[node] = None; }

        for node in (mark.nodes..self.nodes.len()).rev() {
            for part in self.nodes.keys()[node].parts() { self.parents[part.node].pop(); }
        }

        self.nodes.truncate(mark.nodes);
        self.truth.truncate(mark.nodes);
        self.parents.truncate(mark.nodes);
        self.conditions.truncate(mark.conditions);
        self.literals.truncate(mark.conditions);
        self.equalities.truncate(mark.equalities);
        self.calls.truncate(mark.calls);
        self.arguments.truncate(mark.arguments);
        self.terms.undo(mark.terms);
        self.compared = mark.compared;
        self.replacements = mark.replacements;
        self.replaced = mark.replaced;
        self.next = self.trail.len();
        self.contradiction = false;
        self.assumed = false;
    }

    fn value(&self, literal: Literal) -> Option<bool> { self.truth[literal.node].map(|value| value == literal.holds) }

    fn assume(&mut self, condition: &ExecutionCondition, holds: bool) {
        if condition.contains_unknown() {
            return condition.clone().assume_with(holds, &mut |condition, holds| self.assume(&condition, holds));
        }

        let literal = self.literal(condition);

        self.establish(if holds { literal } else { !literal });
    }

    fn establish(&mut self, literal: Literal) {
        if literal.node == UNKNOWN.node { return; }

        match self.truth[literal.node] {
            Some(value) => self.contradiction |= value != literal.holds,
            None => {
                self.truth[literal.node] = Some(literal.holds);
                self.trail.push(literal.node);
            }
        }
    }

    fn add(&mut self, node: Node) -> Literal {
        let (id, new) = self.nodes.insert(node);

        if new {
            self.truth.push(None);
            self.parents.push(Vec::new());

            for part in self.nodes.keys()[id].parts() { self.parents[part.node].push(id); }

            self.update(id);
        }

        Literal { node: id, holds: true }
    }

    fn all(&mut self, parts: Vec<Literal>) -> Literal { self.add(Node::All(parts)) }

    fn any(&mut self, parts: impl IntoIterator<Item = Literal>) -> Literal {
        !self.all(parts.into_iter().map(|part| !part).collect())
    }

    fn literal(&mut self, condition: &ExecutionCondition) -> Literal {
        if let Some(id) = self.conditions.get(condition) { return self.literals[id]; }

        let literal = self.new_literal(condition);

        self.conditions.insert(condition.clone());
        self.literals.push(literal);

        literal
    }

    fn new_literal(&mut self, condition: &ExecutionCondition) -> Literal {
        match condition.kind() {
            K::Boolean(value) => Literal { holds: *value, ..TRUE },
            K::CapturedValue { value, .. } | K::DeferredValue { value, .. } | K::Borrowed(value)
                | K::Observation { contents: value, .. } => self.literal(value),
            K::Entry { condition: value, captured } => {
                let part = self.literal(value);

                if *captured && !value.contains_trusted() && !value.observes_live(None) { part }
                    else { self.add(Node::Entry(condition.clone(), part)) }
            }
            K::Trusted(value) => {
                let part = self.literal(value);

                if condition.contains_unknown() { UNKNOWN } else { self.add(Node::Trusted(condition.clone(), part)) }
            }
            K::Operation(BoundOperator::LogicalNot, operands) => !self.literal(&operands[0]),
            K::Operation(BoundOperator::LogicalAnd, operands) => {
                let parts = operands.iter().map(|operand| self.literal(operand)).collect();

                self.all(parts)
            }
            K::Operation(BoundOperator::LogicalOr, operands) => {
                let parts = operands.iter().map(|operand| self.literal(operand)).collect::<Vec<_>>();

                self.any(parts)
            }
            _ if condition.contains_unknown() => UNKNOWN,
            K::ValueAlias(left, right) => self.equal(left, right),
            K::Operation(BoundOperator::Equal, operands) => self.equal(&operands[0], &operands[1]),
            K::Operation(BoundOperator::NotEqual, operands) => !self.equal(&operands[0], &operands[1]),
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

    fn add_calls(&mut self, condition: &ExecutionCondition) {
        for call in condition.observations() {
            if !is_same_call(call, call) { continue; }

            let (id, new) = self.calls.insert(call.clone());

            if !new { continue; }

            let others = self.calls.keys()[..id].iter().filter(|other| is_same_call(call, other)).cloned().collect::<Vec<_>>();

            if !others.is_empty() { self.add_arguments(call); }

            for other in others { self.add_arguments(&other); }
        }
    }

    fn add_arguments(&mut self, condition: &ExecutionCondition) {
        // References to equal integers are still different references.
        let values = condition.observations().skip(1)
            .filter(|argument| !argument.is_reference() && std::ptr::eq(*argument, argument.computed_value()));

        for argument in values.filter(|argument| self.types.is_integer(argument)) {
            let term = self.terms.term(argument, &self.types);

            let (_, new) = self.arguments.insert((argument.clone(), term));

            if new { self.compared = None; }
        }
    }

    fn equal(&mut self, left: &ExecutionCondition, right: &ExecutionCondition) -> Literal {
        if left.computed_value() == right.computed_value() { return TRUE; }

        let literal = if self.types.is_integer(left) || self.types.is_integer(right) {
            let parts = vec![self.compare(left, right, false), self.compare(right, left, false)];

            self.all(parts)
        } else if self.types.is_boolean(left) || self.types.is_boolean(right) {
            let (left, right) = (self.literal(left), self.literal(right));

            self.add(Node::Same([left, right]))
        } else {
            let (first, second) = if left < right { (left, right) } else { (right, left) };

            self.add(Node::Equal(first.clone(), second.clone()))
        };

        self.equalities.push((literal, left.clone(), right.clone()));

        literal
    }

    fn compare(&mut self, left: &ExecutionCondition, right: &ExecutionCondition, strict: bool) -> Literal {
        self.add_calls(left);
        self.add_calls(right);

        let integer = self.types.is_integer(left) || self.types.is_integer(right);

        let (left, right) = (self.terms.term(left, &self.types), self.terms.term(right, &self.types));

        if integer { self.add_products(&left, &right, strict); }

        self.comparison(&left, &right, strict, integer)
    }

    fn comparison(&mut self, left: &Term, right: &Term, strict: bool, integer: bool) -> Literal {
        let (comparison, opposite) = Comparison::new(left, right, strict, integer);

        if integer && comparison.left == comparison.right {
            return Literal { holds: (comparison.limit >= BigInt::ZERO) != opposite, ..TRUE };
        }

        Literal { holds: !opposite, ..self.add(Node::Comparison(comparison)) }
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
        let parts = [self.comparison(y, &zero, false, true), self.comparison(x, &quotient, false, true)];
        let meaning = self.any(parts);
        let same = self.add(Node::Same([product, meaning]));
        let rule = self.any(positive.map(|part| !part).into_iter().chain([same]));

        self.establish(rule);
    }

    /// Passes truth between a condition and its parts in both directions.
    fn update(&mut self, id: usize) {
        let node = Literal { node: id, holds: true };

        match &self.nodes.keys()[id] {
            Node::True | Node::Unknown | Node::Value(_) | Node::Equal(..) => {}
            Node::Comparison(_) => self.compared = None,
            Node::Variant(variant, value) => {
                let others = self.nodes.keys().iter().enumerate().filter(|(_, node)| {
                    matches!(node, Node::Variant(other, others) if other != variant && others == value)
                }).map(|(id, _)| id).collect::<Vec<_>>();

                if others.iter().any(|other| self.truth[*other] == Some(true)) { self.establish(!node); }

                if self.truth[id] == Some(true) {
                    for other in others { self.establish(Literal { node: other, holds: false }); }
                }
            }
            Node::Trusted(_, part) => {
                if self.truth[id] == Some(true) && !self.assumed { self.establish(*part); }
            }
            Node::Entry(_, part) => match self.value(*part) {
                Some(value) if !self.assumed => self.establish(if value { node } else { !node }),
                _ => {}
            },
            Node::Same([left, right]) => {
                let (left, right) = (*left, *right);

                match (self.truth[id], self.value(left), self.value(right)) {
                    (_, Some(left), Some(right)) => self.establish(if left == right { node } else { !node }),
                    (Some(same), Some(left), None) => self.establish(if same == left { right } else { !right }),
                    (Some(same), None, Some(right)) => self.establish(if same == right { left } else { !left }),
                    _ => {}
                }
            }
            Node::All(parts) => {
                if parts.iter().any(|part| self.value(*part) == Some(false)) { return self.establish(!node); }

                let mut open = parts.iter().copied().filter(|part| self.value(*part).is_none()).collect::<Vec<_>>();

                open.dedup();

                match (self.truth[id], open.as_slice()) {
                    (_, []) => self.establish(node),
                    (Some(true), _) => for part in open { self.establish(part); },
                    (Some(false), [last]) => self.establish(!*last),
                    _ => {}
                }
            }
        }
    }

    /// Adds everything that follows, until nothing new follows.
    fn conclude(&mut self) {
        loop {
            while let Some(id) = self.trail.get(self.next).copied() {
                if self.contradiction { return; }

                self.next += 1;
                self.update(id);

                for index in 0..self.parents[id].len() { self.update(self.parents[id][index]); }
            }

            if self.contradiction { return; }

            let equal = match &self.compared {
                Some(equal) => Arc::clone(equal),
                None => match self.compare_all() {
                    Some(equal) => Arc::clone(self.compared.insert(Arc::new(equal))),
                    None => {
                        self.contradiction = true;

                        return;
                    }
                },
            };

            if self.next < self.trail.len() { continue; }

            self.replace(equal);

            if self.next == self.trail.len() && self.compared.is_some() { return; }
        }
    }

    fn comparisons(&self) -> impl Iterator<Item = (usize, &Comparison)> {
        self.nodes.keys().iter().enumerate().filter_map(|(id, node)| match node {
            Node::Comparison(comparison) => Some((id, comparison)),
            _ => None,
        })
    }

    fn limits(&self) -> Option<Limits> {
        let known = self.comparisons().filter_map(|(id, comparison)| Some((comparison, self.truth[id]?)));

        self.terms.limits(known)
    }

    /// Decides comparisons from the known ones. Returns the integers that equal each other.
    fn compare_all(&mut self) -> Option<Equalities> {
        if self.comparisons().next().is_none() { return Some(Vec::new()); }

        let mut limits = self.limits()?;

        let decided = self.comparisons().filter(|(id, _)| self.truth[*id].is_none())
            .filter_map(|(id, comparison)| Some(Literal { node: id, holds: limits.truth(comparison)? })).collect::<Vec<_>>();

        let mut equal = Vec::new();

        for (index, (left, term)) in self.arguments.keys().iter().enumerate() {
            for (right, other) in &self.arguments.keys()[..index] {
                if left != right && limits.equal(term, other) { equal.push((left.clone(), right.clone())); }
            }
        }

        for literal in decided { self.establish(literal); }

        Some(equal)
    }

    /// Writes all conditions with one value for all values that equal each other.
    fn replace(&mut self, equal: Arc<Equalities>) {
        let known = self.equalities.iter().filter(|(literal, _, _)| self.value(*literal) == Some(true));
        let count = known.clone().count();

        // Known equalities stay known until a question ends.
        if self.replaced.0 == count && self.replaced.1.as_ref().is_some_and(|before| **before == *equal) { return; }

        let known = known.map(|(_, left, right)| (left.clone(), right.clone()));
        let replacements = representatives(known.chain(equal.iter().cloned()));

        self.replaced = (count, Some(equal));

        if *self.replacements.entries() == replacements { return; }

        self.replacements = Arc::new(EqualValues::new(replacements));

        self.replace_in(0);
    }

    fn replace_in(&mut self, first: usize) {
        let replacements = Arc::clone(&self.replacements);

        for index in first..self.conditions.len() {
            let condition = &self.conditions.keys()[index];

            // The parts of a formula are conditions of their own.
            if matches!(condition.kind(), K::Operation(BoundOperator::LogicalNot | BoundOperator::LogicalAnd
                | BoundOperator::LogicalOr, _)) { continue; }

            let Some(rewritten) = replacements.rewrite(condition) else { continue; };

            let (literal, rewritten) = (self.literals[index], self.literal(&rewritten));

            if [literal, rewritten].contains(&UNKNOWN) { continue; }

            let same = match self.value(literal) {
                Some(holds) => if holds { rewritten } else { !rewritten },
                None => self.add(Node::Same([literal, rewritten])),
            };

            self.establish(same);
        }
    }
}

/// Whether two calls or operations differ at most in their operands.
fn is_same_call(left: &ExecutionCondition, right: &ExecutionCondition) -> bool {
    match (left.kind(), right.kind()) {
        (K::Predicate(left, ..), K::Predicate(right, ..)) => left == right,
        (K::Call(left, ..), K::Call(right, ..)) => left == right,
        (K::Operation(left, _), K::Operation(right, _)) => left == right && super::types::is_arithmetic(*left)
            && !matches!(left, BoundOperator::Add | BoundOperator::Subtract),
        _ => false,
    }
}

/// The smallest of all values that equal each other stands for them.
fn representatives(
    equal: impl Iterator<Item = (ExecutionCondition, ExecutionCondition)>,
) -> BTreeMap<ExecutionCondition, ExecutionCondition> {
    fn find(parents: &HashMap<ExecutionCondition, ExecutionCondition>, value: &ExecutionCondition) -> ExecutionCondition {
        let mut value = value;

        while let Some(parent) = parents.get(value) { value = parent; }

        value.clone()
    }

    let mut parents = HashMap::new();

    for (left, right) in equal {
        let (left, right) = (find(&parents, &left), find(&parents, &right));

        match left.depth().cmp(&right.depth()).then_with(|| left.cmp(&right)) {
            std::cmp::Ordering::Less => { parents.insert(right, left); }
            std::cmp::Ordering::Greater => { parents.insert(left, right); }
            std::cmp::Ordering::Equal => {}
        }
    }

    let values = parents.keys().cloned().collect::<BTreeSet<_>>();

    values.into_iter().map(|value| {
        let first = find(&parents, &value);

        (value, first)
    }).collect()
}
