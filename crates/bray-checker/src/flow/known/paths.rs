use std::rc::Rc;

use bray_bound_tree::BoundOperator;
use bray_ir::{MirBlockId, MirOperand, MirPatternPredicate, MirPlace, MirStorageId, MirSwitchCase, MirTerminatorKind};
use bray_symbols::{ConstantTermData, ConstantTermId, SemanticValueStoreError};

use hashbrown::HashMap;

use super::find::{BlockFacts, BodyPremises, Fact};
use super::inputs::BodyInput;
use crate::execution_guarantees::{decode_completion, decode_condition};
use crate::flow::dataflow::BodyLocation;
use crate::flow::facts::block_index;
use crate::flow::terms::{MetEdge, absent, constant_term};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What each name that paths meet with at a block stands for on one edge into it.
pub(super) type MetValues = [(ExecutionCondition, ExecutionCondition)];

/// A condition that held when a body started.
pub(super) struct EntryClause {
    pub(super) condition: ConstantTermId,
    moment: Moment,
}

/// What a clause speaks of.
#[derive(Clone, Copy)]
enum Moment {
    /// Constants, which are the same everywhere.
    Always,
    /// The inputs when the declaration starts.
    Start,
    /// The inputs and the result when the declaration completes, and the inputs when it started.
    Completion,
}

impl BodyPremises<'_> {
    /// Returns what held when the body started: its own `requires`, whether the caller proved them or they were
    /// asserted, what the types of its inputs require of them, and what the initializers of its statics establish.
    pub(super) fn entry_facts(&self) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let conditions = self.entry_conditions()?;

        let mut facts = conditions.iter().flat_map(|condition| self.held(condition)).collect::<Vec<_>>();

        // A requirement can say something about the type alone, which no mention of the value brings up.
        for input in &self.inputs {
            facts.extend(self.implied_by(&input.entry).iter().cloned());
        }

        facts.extend(
            self.callees
                .of_statics(|storage| self.terms.operand_at_entry(&self.static_operand(storage)))?,
        );

        Ok(facts)
    }

    /// Returns the operand that reads a static whole.
    pub(super) fn static_operand(&self, storage: MirStorageId) -> MirOperand {
        let ty = self.unit.storage(storage).expect("a static of the body has storage").ty();

        MirOperand::Move(MirPlace::new(storage, [], ty))
    }

    /// Returns the conditions that held when the body started, with their trusted parts.
    fn entry_conditions(&self) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        self.entry_clauses()
            .map(|clause| match self.clause_inputs(&clause, &self.inputs) {
                (current, None) => decode_condition(self.constants, clause.condition, &current),
                (current, Some(entry)) => decode_completion(self.constants, clause.condition, &current, &entry),
            })
            .chain(self.old_names().map(Ok))
            .collect()
    }

    /// Says how the inputs that a postcondition names through `old` belong to the inputs that it names directly.
    fn old_names(&self) -> impl Iterator<Item = ExecutionCondition> {
        self.inputs.iter().zip(self.clauses.inputs).filter_map(|(input, ty)| {
            let old = input.old.as_ref()?;

            if input.entry == input.start {
                return Some(ExecutionCondition::value_alias(old.clone(), input.start.clone()));
            }

            // The elements of a slice can change, but its length can't.
            self.terms.borrows_slice(*ty).then(|| {
                let [old, current] = [old, &input.start].map(|slice| self.length(slice, *ty));

                Some(ExecutionCondition::value_alias(old?, current?))
            })?
        })
    }

    /// Returns the clauses of the declaration that held when the body started.
    pub(super) fn entry_clauses(&self) -> impl Iterator<Item = EntryClause> {
        let clauses = |conditions: &[ConstantTermId], moment| {
            conditions
                .iter()
                .map(|condition| EntryClause { condition: *condition, moment })
                .collect::<Vec<_>>()
        };

        let established = self.clauses.completion.map_or(&[][..], |completion| completion.established);

        [
            clauses(self.clauses.constraints, Moment::Always),
            clauses(self.clauses.requires, Moment::Start),
            clauses(established, Moment::Completion),
        ]
        .into_iter()
        .flatten()
    }

    /// Returns the inputs that a clause speaks of, and what they were when the declaration started where the clause
    /// tells that apart.
    pub(super) fn clause_inputs(
        &self,
        clause: &EntryClause,
        inputs: &[BodyInput],
    ) -> (Vec<ExecutionCondition>, Option<Vec<ExecutionCondition>>) {
        let before = || {
            let declared = inputs.iter().take(self.clauses.inputs.len());

            declared.map(|input| input.entry.clone()).collect()
        };

        match clause.moment {
            Moment::Always => (Vec::new(), None),
            Moment::Start => (before(), None),
            Moment::Completion => (inputs.iter().map(|input| input.start.clone()).collect(), Some(before())),
        }
    }

    /// Returns what taking the edge from `from` to `to` says. Only an edge to a target no other edge of the terminator
    /// shares says anything.
    pub(super) fn edge_facts(&self, from: MirBlockId, to: MirBlockId) -> Vec<Fact> {
        let terminator = self.block(from).terminator().kind();
        let mut targets = Vec::new();

        terminator.for_each_successor(|target| targets.push(target));

        if targets.iter().filter(|target| **target == to).count() != 1 {
            return Vec::new();
        }

        let at = BodyLocation::Terminator(from);

        match terminator {
            // A count that a trusted condition speaks of is within the size limit where the condition holds.
            MirTerminatorKind::Branch { condition, then_edge, .. } => {
                let condition = self.terms.operand_at(at, condition);
                let holds = then_edge.target() == to;

                let bounds = if holds {
                    self.groups.types().size_bounds(self.constants, &condition)
                } else {
                    Vec::new()
                };

                std::iter::once((condition, holds))
                    .chain(bounds.into_iter().map(|bound| (bound, true)))
                    .collect()
            }
            MirTerminatorKind::PatternBranch { subject, predicate, matched, .. } => self
                .pattern_test(at, subject, *predicate)
                .map(|test| (test, matched.target() == to))
                .into_iter()
                .collect(),
            MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
                let completions = self.cleanups.completions(from, to);
                let discriminant = self.terms.operand_at(at, discriminant);

                let equals = |case: &MirSwitchCase| {
                    ExecutionCondition::operation(
                        BoundOperator::Equal,
                        vec![
                            discriminant.clone(),
                            constant_term(self.constants, case.value()),
                        ],
                    )
                };

                if otherwise.target() == to {
                    cases.iter().map(|case| (equals(case), false)).chain(completions).collect()
                } else {
                    cases
                        .iter()
                        .find(|case| case.edge().target() == to)
                        .map(|case| (equals(case), true))
                        .into_iter()
                        .chain(completions)
                        .collect()
                }
            }
            _ => Vec::new(),
        }
    }

    /// Whether a path leads from a block back to its start.
    pub(super) fn starts_loop(&self, block: MirBlockId) -> bool {
        self.loop_ends(block).next().is_some()
    }

    /// Returns the blocks from which a path that went through a block gets back to its start.
    pub(super) fn loop_ends(&self, block: MirBlockId) -> impl Iterator<Item = MirBlockId> {
        let position = self.facts.position(block);

        self.facts
            .predecessors(block)
            .iter()
            .copied()
            .filter(move |from| self.facts.position(*from) >= position)
    }

    /// Returns the edges into a block where paths meet, with what each name that they meet with stands for on them, or
    /// `None` when a path comes in without an edge.
    pub(super) fn met_edges(&self, block: MirBlockId) -> Option<Rc<[MetEdge]>> {
        let edges = self.terms.met_values(block);

        // The frame can also be abandoned for a block while it is suspended, and no terminator has that edge.
        (edges.len() == self.facts.entry_count(block)).then_some(edges)
    }

    /// Returns what holds where paths meet. A condition that holds on only some of the paths holds under the condition
    /// that execution took one of those. No expression names that a path was taken. At least one of them was. Returns how
    /// many path conditions the facts use too, from `first` on.
    pub(super) fn met_facts(&self, blocks: &[BlockFacts], block: MirBlockId, first: u32) -> (Vec<Fact>, u32) {
        let Some(edges) = self.met_edges(block) else {
            return (Vec::new(), 0);
        };

        for (name, value) in edges.iter().flat_map(|(_, values)| &**values) {
            self.groups.name_result(name, value);
        }

        let dominator = self.dominator(block);

        let held = edges.iter().map(|(from, values)| {
            let values = values
                .iter()
                .map(|(name, value)| (ExecutionCondition::value_alias(name.clone(), value.clone()), true));

            let mut facts = self.edge_facts(*from, block);

            self.add_facts_since(blocks, dominator, *from, block, &mut facts);

            facts.extend(values);

            facts
        });

        let (mut facts, paths) = join(held, first);

        // Names that stand for the same value on every path are equal, whichever path was taken.
        facts.extend(equal_names(edges.iter().map(|(_, values)| &**values)));

        (facts, paths)
    }

    /// Adds what the blocks on the path from the end of `dominator` through the edge from `from` to `join` say.
    pub(super) fn add_facts_since<F: Clone>(
        &self,
        blocks: &[BlockFacts<F>],
        dominator: MirBlockId,
        from: MirBlockId,
        join: MirBlockId,
        facts: &mut Vec<F>,
    ) {
        let mut current = from;
        let mut next = None;

        loop {
            let added = &blocks[block_index(current)];

            for operation in &added.operations {
                let completes = match next {
                    Some(next) => self.completes(current, operation.operation, Some(next)),
                    None => self
                        .checked_outcome(current, operation.operation)
                        .is_none_or(|checked| checked.completes_into(join)),
                };

                // Every path from the dominator starts the operation, but it may complete on this one only.
                if current == dominator {
                    if completes && !self.completes(current, operation.operation, Some(join)) {
                        facts.extend_from_slice(&operation.completed);
                    }
                } else {
                    facts.extend(operation.holding(completes).cloned());
                }
            }

            if current == dominator {
                return;
            }

            facts.extend_from_slice(&added.start);

            next = Some(current);
            current = self.dominator(current);
        }
    }

    /// Returns the condition a pattern test of `subject` checks. Shape tests say nothing a proof reads.
    pub(in crate::flow) fn pattern_test(
        &self,
        at: BodyLocation,
        subject: &MirOperand,
        predicate: MirPatternPredicate,
    ) -> Option<ExecutionCondition> {
        let term = self.terms.observed_at(at, subject);

        let (operator, expected) = match predicate {
            MirPatternPredicate::ActiveUnionVariant(variant) => {
                return Some(term.matches_variant(variant));
            }
            MirPatternPredicate::Literal(value) => (BoundOperator::Equal, constant_term(self.constants, value)),
            MirPatternPredicate::Constant(constant) => {
                let ConstantTermData::Value(value) = self.constants.constant_term_data(constant) else {
                    return None;
                };

                (BoundOperator::Equal, constant_term(self.constants, *value))
            }
            MirPatternPredicate::NullableAbsent | MirPatternPredicate::NullablePresent => {
                let ty = self.unit.operand_type(subject).expect("a pattern subject has a type");

                let operator = if predicate == MirPatternPredicate::NullablePresent {
                    BoundOperator::NotEqual
                } else {
                    BoundOperator::Equal
                };

                (operator, absent(self.constants, ty))
            }
            MirPatternPredicate::ProductShape(_)
            | MirPatternPredicate::TupleShape(_)
            | MirPatternPredicate::ArrayShape(_)
            | MirPatternPredicate::OwnedTarget => return None,
        };

        Some(ExecutionCondition::operation(operator, vec![term, expected]))
    }
}

/// Returns what holds after one of several alternatives, from what holds on each of them. A condition that holds on only
/// some of them holds under the path conditions of those. Returns how many path conditions the facts use too, from
/// `first` on.
pub(super) fn join(alternatives: impl IntoIterator<Item = Vec<Fact>>, first: u32) -> (Vec<Fact>, u32) {
    let mut positions = HashMap::<Fact, usize>::new();
    let mut held = Vec::<(Fact, Vec<u32>)>::new();
    let mut count = 0;

    for facts in alternatives {
        for fact in facts {
            if fact.0.contains_unknown() {
                continue;
            }

            let index = *positions.entry(fact).or_insert_with_key(|fact| {
                held.push((fact.clone(), Vec::new()));

                held.len() - 1
            });

            let holding = &mut held[index].1;

            if holding.last() != Some(&count) {
                holding.push(count);
            }
        }

        count += 1;
    }

    let all = usize::try_from(count).expect("the alternatives of a body fit in usize");
    let mut facts = Vec::with_capacity(held.len() + 1);

    // Many conditions hold on the same paths.
    let mut guards = HashMap::new();

    for ((condition, holds), holding) in held {
        if holding.len() == all {
            facts.push((condition, holds));

            continue;
        }

        let condition = if holds {
            condition
        } else {
            not(condition)
        };

        let guard = guards
            .entry(holding)
            .or_insert_with_key(|paths| not(took_path(first, paths.iter().copied())));

        facts.push((
            ExecutionCondition::operation(BoundOperator::LogicalOr, vec![guard.clone(), condition]),
            true,
        ));
    }

    if guards.is_empty() {
        return (facts, 0);
    }

    facts.push((took_path(first, 0..count), true));

    (facts, count)
}

/// Returns that execution took one of these paths into a merge, whose path conditions start at `first`.
pub(super) fn took_path(first: u32, paths: impl IntoIterator<Item = u32>) -> ExecutionCondition {
    let taken = |path| ExecutionCondition::new(ExecutionConditionKind::JoinPath(first + path));

    ExecutionCondition::operation(BoundOperator::LogicalOr, paths.into_iter().map(taken).collect())
}

/// Returns that a condition holds if execution took one of these paths into a merge.
pub(super) fn on_paths(
    first: u32,
    paths: impl IntoIterator<Item = u32>,
    condition: ExecutionCondition,
) -> ExecutionCondition {
    ExecutionCondition::operation(BoundOperator::LogicalOr, vec![not(took_path(first, paths)), condition])
}

/// Returns which of the names that paths meet with at a block stand for equal values on each of these edges.
pub(super) fn equal_names<'a>(edges: impl IntoIterator<Item = &'a MetValues>) -> Vec<Fact> {
    let mut edges = edges.into_iter().peekable();

    let mut names = edges
        .peek()
        .into_iter()
        .flat_map(|values| values.iter())
        .map(|(name, _)| (name, Vec::new()))
        .collect::<Vec<_>>();

    for values in edges {
        let values = values.iter().map(|(name, value)| (name, value)).collect::<HashMap<_, _>>();

        for (name, held) in &mut names {
            held.push(values.get(name).copied());
        }
    }

    let mut first = HashMap::new();
    let mut equal = Vec::new();

    for (name, values) in names {
        if values
            .iter()
            .any(|value| value.is_none_or(ExecutionCondition::contains_unknown))
        {
            continue;
        }

        let first = *first.entry(values).or_insert(name);

        if first != name {
            equal.push((ExecutionCondition::value_alias(first.clone(), name.clone()), true));
        }
    }

    equal
}

pub(super) fn not(condition: ExecutionCondition) -> ExecutionCondition {
    ExecutionCondition::operation(BoundOperator::LogicalNot, vec![condition])
}
