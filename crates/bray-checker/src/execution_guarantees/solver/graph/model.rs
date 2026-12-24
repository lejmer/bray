use std::collections::BTreeMap;
use std::sync::Arc;

use bray_symbols::UnionVariantSymbolId;
use hashbrown::HashMap;

use super::super::super::ExecutionCondition;
use super::super::interned::Interned;
use super::super::order::{Comparison, Limits, LimitsMark, NameLevels, Term, Terms};
use super::super::types::ValueTypes;

type Fact = (ExecutionCondition, bool);

/// A node, or its opposite.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Literal {
    pub(super) node: usize,
    pub(super) holds: bool,
}

impl std::ops::Not for Literal {
    type Output = Self;

    fn not(self) -> Self {
        Self { holds: !self.holds, ..self }
    }
}

pub(super) const TRUE: Literal = Literal { node: 0, holds: true };
pub(super) const UNKNOWN: Literal = Literal { node: 1, holds: true };

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) enum Node {
    True,
    /// Nothing decides a condition with an unknown part.
    Unknown,
    /// A condition that the rules don't look into.
    Value(ExecutionCondition),
    /// Integers and booleans also have a condition that means the same.
    Equal([ExecutionCondition; 2], Option<Literal>),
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
            Self::Equal(_, part) => part.as_slice(),
            _ => &[],
        }
    }
}

/// What the graph consisted of before a fact or a question, so that everything newer can be removed again.
struct Mark {
    trail: usize,
    nodes: usize,
    conditions: usize,
    calls: usize,
    arguments: usize,
    quotients: usize,
    replaced: usize,
    terms: [usize; 2],
    seen: Compared,
    compared: bool,
    contradiction: bool,
}

/// What the limits took into account.
#[derive(Clone, Copy, Default)]
pub(super) struct Compared {
    pub(super) trail: usize,
    pub(super) nodes: usize,
    pub(super) arguments: usize,
    pub(super) sums: usize,
}

impl Compared {
    const fn is_beyond(self, other: Self) -> bool {
        self.trail > other.trail
            || self.nodes > other.nodes
            || self.arguments > other.arguments
            || self.sums > other.sums
    }
}

/// The conditions that hold at one point, and everything that follows from them. The newest facts can be removed again, so
/// that the graph can go on to another point that shares the older ones.
pub(in crate::execution_guarantees::solver) struct Graph {
    pub(super) facts: Vec<Fact>,
    /// Whether a fact is about each integer of a range.
    names_positions: bool,
    /// What the graph consisted of before each fact.
    marks: Vec<Mark>,
    /// How many facts were added, also those that were removed again.
    #[cfg(test)]
    learned: usize,
    pub(super) types: Arc<ValueTypes>,
    pub(super) nodes: Interned<Node>,
    pub(super) truth: Vec<Option<bool>>,
    /// The nodes that contain each node.
    pub(super) parents: Vec<Vec<usize>>,
    /// Nodes in the order in which they were decided.
    pub(super) trail: Vec<usize>,
    /// The first node of the trail whose consequences are missing.
    pub(super) next: usize,
    pub(super) conditions: Interned<ExecutionCondition>,
    pub(super) literals: Vec<Literal>,
    /// The conditions that use a value in a way that only equal values can replace.
    pub(super) uses: HashMap<ExecutionCondition, Vec<usize>>,
    /// Leads from a value to a simpler one that equals it.
    pub(super) replacements: BTreeMap<ExecutionCondition, ExecutionCondition>,
    /// The replaced values in order.
    pub(super) replaced: Vec<ExecutionCondition>,
    /// Conditions with a replaced value.
    pub(super) outdated: Vec<usize>,
    /// The divisions by a constant, each with the divided value, the divisor and the quotient.
    pub(super) quotients: Vec<[Term; 3]>,
    /// Calls and operations whose results are equal when their operands are.
    pub(super) calls: Interned<ExecutionCondition>,
    /// The integers inside them, as soon as two calls differ in nothing else.
    pub(super) arguments: Interned<(ExecutionCondition, Term)>,
    pub(super) terms: Terms,
    /// The nodes that compare integers or real numbers.
    pub(super) comparisons: Vec<usize>,
    pub(super) limits: Limits,
    pub(super) seen: Compared,
    /// What the limits took into account before each time that they learned something.
    pub(super) steps: Vec<(Compared, LimitsMark)>,
    /// Whether the limits took everything into account.
    pub(super) compared: bool,
    pub(super) contradiction: bool,
    /// Follows from an assumption, which is no evidence for a trusted condition.
    pub(super) assumed: bool,
}

impl Graph {
    pub(in crate::execution_guarantees::solver) fn new(types: Arc<ValueTypes>, names: Arc<NameLevels>) -> Self {
        let mut graph = Self {
            facts: Vec::new(),
            names_positions: false,
            marks: Vec::new(),
            #[cfg(test)]
            learned: 0,
            types,
            nodes: Interned::new(),
            truth: Vec::new(),
            parents: Vec::new(),
            trail: Vec::new(),
            next: 0,
            conditions: Interned::new(),
            literals: Vec::new(),
            uses: HashMap::new(),
            replacements: BTreeMap::new(),
            replaced: Vec::new(),
            outdated: Vec::new(),
            quotients: Vec::new(),
            calls: Interned::new(),
            arguments: Interned::new(),
            terms: Terms::new(names),
            comparisons: Vec::new(),
            limits: Limits::new(),
            seen: Compared::default(),
            steps: Vec::new(),
            compared: false,
            contradiction: false,
            assumed: false,
        };

        graph.add(Node::True);
        graph.add(Node::Unknown);
        graph.establish(TRUE);
        graph.conclude();

        graph
    }

    #[cfg(test)]
    pub(in crate::execution_guarantees::solver) const fn learned_facts(&self) -> usize {
        self.learned
    }

    #[cfg(test)]
    pub(in crate::execution_guarantees::solver) const fn calculated_ranges(&self) -> usize {
        self.limits.calculations()
    }

    #[cfg(test)]
    pub(in crate::execution_guarantees::solver) const fn compared_pairs(&self) -> usize {
        self.limits.comparisons()
    }

    /// Removes what the limits learned last.
    pub(super) fn forget_step(&mut self) {
        let (seen, limits) = self.steps.pop().expect("the limits learned what they took into account");

        self.limits.undo(limits);
        self.seen = seen;
        self.compared = false;
    }

    /// Goes to the point where exactly these facts hold.
    pub(in crate::execution_guarantees::solver) fn go_to(&mut self, facts: &[Fact]) {
        let is_same = |((left, left_holds), (right, right_holds)): &(&Fact, &Fact)| {
            left.address() == right.address() && left_holds == right_holds
        };

        let shared = self.facts.iter().zip(facts).take_while(is_same).count();

        // The oldest mark goes back over all newer ones.
        let newer = self.marks.split_off(shared);

        if let Some(mark) = newer.into_iter().next() {
            self.undo(mark);
            self.facts.truncate(shared);
        }

        for fact in &facts[shared..] {
            self.add_fact(fact);
        }

        self.names_positions = facts.iter().any(|(condition, _)| condition.names_position());

        // Comparing takes all facts into account, so once after the last one is enough.
        self.conclude();
    }

    fn add_fact(&mut self, fact: &Fact) {
        #[cfg(test)]
        {
            self.learned += 1;
        }

        self.marks.push(self.mark());

        // The graph outlives the point that the fact is from.
        self.facts.push(fact.clone());

        // Facts that contradict each other prove everything already.
        if !self.contradiction {
            self.assume(&fact.0, fact.1);
            self.propagate();
        }
    }

    pub(in crate::execution_guarantees::solver) fn contradicts(&mut self) -> bool {
        if self.contradiction || !self.names_positions {
            return self.contradiction;
        }

        let start = self.mark();

        self.relate_elements(None);
        self.conclude();

        let contradicts = self.contradiction;

        self.undo(start);

        contradicts
    }

    pub(in crate::execution_guarantees::solver) fn decide(&mut self, goal: &ExecutionCondition) -> Option<bool> {
        if self.contradiction {
            return self.stated(goal);
        }

        if let Some(answer) = self.conditions.get(goal).and_then(|id| self.value(self.literals[id])) {
            return Some(answer);
        }

        let start = self.mark();
        let literal = self.literal(goal);

        self.conclude();

        if !self.contradiction && self.value(literal).is_none() {
            self.relate_parts(goal);

            if self.names_positions || goal.names_position() {
                self.relate_elements(Some(goal));
            }

            self.conclude();
        }

        let mut answer = if self.contradiction {
            self.stated(goal)
        } else {
            self.value(literal)
        };

        if answer.is_none() && !self.contradiction && !self.is_alone(literal.node, None) {
            answer = [true, false]
                .into_iter()
                .find(|value| {
                    self.refutes(&[if *value {
                        !literal
                    } else {
                        literal
                    }])
                })
                .or_else(|| self.decide_equal_booleans(literal));
        }

        self.undo(start);

        answer
    }

    /// Decides an equality of two booleans from its halves. Each half assumes one side, which leaves nothing to choose.
    fn decide_equal_booleans(&mut self, literal: Literal) -> Option<bool> {
        let Node::Equal(_, Some(part)) = &self.nodes.keys()[literal.node] else {
            return None;
        };

        let Node::Same([left, right]) = self.nodes.keys()[part.node] else {
            return None;
        };

        let equal = literal.holds == part.holds;

        if self.refutes(&[left, !right]) && self.refutes(&[!left, right]) {
            Some(equal)
        } else if self.refutes(&[left, right]) && self.refutes(&[!left, !right]) {
            Some(!equal)
        } else {
            None
        }
    }

    /// Whether the facts contradict the assumptions.
    fn refutes(&mut self, assumptions: &[Literal]) -> bool {
        let before = self.mark();

        self.assumed = true;

        for assumption in assumptions {
            self.establish(*assumption);
        }

        self.conclude();

        let contradicts = self.contradiction;

        self.undo(before);

        contradicts
    }

    /// Whether no condition outside of `parent` depends on this one.
    fn is_alone(&self, node: usize, parent: Option<usize>) -> bool {
        let parts = |parts: &[Literal]| {
            parts
                .iter()
                .all(|part| self.truth[part.node].is_some() || self.is_alone(part.node, Some(node)))
        };

        self.parents[node] == parent.as_slice()
            && match &self.nodes.keys()[node] {
                Node::All(operands) => parts(operands),
                Node::Same(operands) => parts(operands),
                Node::Equal(values, part) => {
                    parts(part.as_slice()) && !values.iter().any(|value| self.uses.contains_key(value))
                }
                Node::Unknown | Node::Value(_) | Node::Trusted(..) | Node::Entry(..) => true,
                Node::Variant(_, value) => self.nodes.keys().iter().zip(&self.parents).all(|(node, parents)| {
                    parents.is_empty() || !matches!(node, Node::Variant(_, other) if other == value)
                }),
                _ => false,
            }
    }

    /// Contradicting facts prove everything. Then only a fact itself is an answer.
    fn stated(&self, goal: &ExecutionCondition) -> Option<bool> {
        self.facts
            .iter()
            .find(|(condition, _)| condition == goal)
            .map(|(_, holds)| *holds)
    }

    fn mark(&self) -> Mark {
        Mark {
            trail: self.trail.len(),
            nodes: self.nodes.len(),
            conditions: self.conditions.len(),
            calls: self.calls.len(),
            arguments: self.arguments.len(),
            quotients: self.quotients.len(),
            replaced: self.replaced.len(),
            terms: self.terms.mark(),
            seen: self.seen,
            compared: self.compared,
            contradiction: self.contradiction,
        }
    }

    fn undo(&mut self, mark: Mark) {
        for node in self.trail.drain(mark.trail..) {
            self.truth[node] = None;
        }

        for node in (mark.nodes..self.nodes.len()).rev() {
            for part in self.nodes.keys()[node].parts() {
                self.parents[part.node].pop();
            }
        }

        self.nodes.truncate(mark.nodes);
        self.truth.truncate(mark.nodes);
        self.parents.truncate(mark.nodes);

        for condition in mark.conditions..self.conditions.len() {
            for value in self.arguments_of(&self.conditions.keys()[condition]) {
                let Some(uses) = self.uses.get_mut(&value) else {
                    continue;
                };

                uses.retain(|user| *user < mark.conditions);

                if uses.is_empty() {
                    self.uses.remove(&value);
                }
            }
        }

        for value in self.replaced.drain(mark.replaced..) {
            self.replacements.remove(&value);
        }

        self.outdated.clear();
        self.conditions.truncate(mark.conditions);
        self.literals.truncate(mark.conditions);
        self.calls.truncate(mark.calls);
        self.arguments.truncate(mark.arguments);
        self.quotients.truncate(mark.quotients);
        self.terms.undo(mark.terms);
        self.compared = mark.compared;

        while self.seen.is_beyond(mark.seen) {
            self.forget_step();
        }

        while self.comparisons.pop_if(|node| *node >= mark.nodes).is_some() {}

        self.next = self.trail.len();
        self.contradiction = mark.contradiction;
        self.assumed = false;
    }

    pub(super) fn value(&self, literal: Literal) -> Option<bool> {
        self.truth[literal.node].map(|value| value == literal.holds)
    }

    fn assume(&mut self, condition: &ExecutionCondition, holds: bool) {
        if condition.contains_unknown() {
            return condition
                .clone()
                .assume_with(holds, &mut |condition, holds| self.assume(&condition, holds));
        }

        let literal = self.literal(condition);

        self.establish(if holds {
            literal
        } else {
            !literal
        });
    }

    pub(super) fn establish(&mut self, literal: Literal) {
        if literal.node == UNKNOWN.node {
            return;
        }

        match self.truth[literal.node] {
            Some(value) => self.contradiction |= value != literal.holds,
            None => {
                self.truth[literal.node] = Some(literal.holds);
                self.trail.push(literal.node);
            }
        }
    }

    pub(super) fn add(&mut self, node: Node) -> Literal {
        let (id, new) = self.nodes.insert(node);

        if new {
            self.truth.push(None);
            self.parents.push(Vec::new());

            if matches!(self.nodes.keys()[id], Node::Comparison(_)) {
                self.comparisons.push(id);
            }

            for part in self.nodes.keys()[id].parts() {
                self.parents[part.node].push(id);
            }

            self.update(id);
        }

        Literal { node: id, holds: true }
    }

    pub(super) fn all(&mut self, parts: Vec<Literal>) -> Literal {
        self.add(Node::All(parts))
    }

    pub(super) fn any(&mut self, parts: impl IntoIterator<Item = Literal>) -> Literal {
        !self.all(parts.into_iter().map(|part| !part).collect())
    }
}
