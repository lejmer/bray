use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use bray_ir::{MirBlockId, MirOperand, MirPatternPredicate, MirSwitchCase, MirTerminatorKind};
use bray_symbols::{ConstantTermData, ConstantValueData, ConstantValueKind, SemanticValueStoreError};

use hashbrown::HashMap;

use super::find::{BodyPremises, Fact, KnownFacts};
use crate::body::dataflow::BodyLocation;
use crate::body::facts::block_index;
use crate::body::terms::constant_term;
use crate::execution_guarantees::{decode_completion, decode_condition};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What each name that paths meet with at a block stands for on one edge into it.
pub(super) type MetValues = [(ExecutionCondition, ExecutionCondition)];

/// The block that an edge leaves, and what the names at its target stand for on it.
pub(super) type MetEdge = (MirBlockId, Vec<(ExecutionCondition, ExecutionCondition)>);

impl BodyPremises<'_> {
    /// Returns what held when the body started: its own `requires`, whether the caller proved them or they were
    /// asserted.
    pub(super) fn entry_facts(&self) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let conditions = self.entry_conditions()?;

        Ok(conditions.iter().flat_map(|condition| self.held(condition)).collect())
    }

    /// Returns the conditions that held when the body started, with their trusted parts.
    pub(super) fn entry_conditions(&self) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let declared = self.inputs.iter().take(self.clauses.inputs.len());
        let before = declared.map(|input| input.entry.clone()).collect::<Vec<_>>();
        let mut conditions = Vec::new();

        for condition in self.clauses.constraints {
            conditions.push(decode_condition(self.constants, *condition, &[])?);
        }

        for condition in self.clauses.requires {
            conditions.push(decode_condition(self.constants, *condition, &before)?);
        }

        if let Some(completion) = self.clauses.completion {
            let after = self.inputs.iter().map(|input| input.start.clone()).collect::<Vec<_>>();

            for condition in completion.established {
                conditions.push(decode_completion(self.constants, *condition, &after, &before)?);
            }
        }

        Ok(conditions)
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
            MirTerminatorKind::Branch { condition, then_edge, .. } => {
                vec![(self.terms.operand_at(at, condition), then_edge.target() == to)]
            }
            MirTerminatorKind::PatternBranch { subject, predicate, matched, .. } => self
                .pattern_test(at, subject, *predicate)
                .map(|test| (test, matched.target() == to))
                .into_iter()
                .collect(),
            MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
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
                    cases.iter().map(|case| (equals(case), false)).collect()
                } else {
                    cases
                        .iter()
                        .find(|case| case.edge().target() == to)
                        .map(|case| (equals(case), true))
                        .into_iter()
                        .collect()
                }
            }
            _ => Vec::new(),
        }
    }

    /// Whether a path leads from a block back to its start.
    pub(super) fn starts_loop(&self, block: MirBlockId) -> bool {
        let position = self.facts.position(block);

        self.facts
            .predecessors(block)
            .iter()
            .any(|from| self.facts.position(*from) >= position)
    }

    /// Returns the edges into a block where paths meet, with what each name that they meet with stands for on them, or
    /// `None` when a path comes in without an edge.
    pub(super) fn met_edges(&self, block: MirBlockId) -> Option<Vec<MetEdge>> {
        let edges = self.terms.met_values(block);

        // The frame can also be abandoned for a block while it is suspended, and no terminator has that edge.
        (edges.len() == self.facts.entry_count(block)).then_some(edges)
    }

    /// Returns what holds where paths meet. A condition that holds on only some of the paths holds under the condition
    /// that execution took one of those. No expression names that a path was taken. At least one of them was.
    pub(super) fn met_facts(&self, known: &KnownFacts, block: MirBlockId, paths: &mut u32) -> Vec<Fact> {
        let Some(edges) = self.met_edges(block) else {
            return Vec::new();
        };

        let dominator = self.dominator(block);

        let held = edges.iter().map(|(from, values)| {
            let values = values
                .iter()
                .map(|(name, value)| (ExecutionCondition::value_alias(name.clone(), value.clone()), true));

            let mut facts = self.facts_since(known, dominator, *from, block);

            facts.extend(values);

            facts
        });

        let mut facts = join(held, paths);

        // Names that stand for the same value on every path are equal, whichever path was taken.
        facts.extend(equal_names(edges.iter().map(|(_, values)| &**values)));

        facts
    }

    /// Returns what the path from the end of `dominator` through the edge from `from` to `join` adds.
    fn facts_since(&self, known: &KnownFacts, dominator: MirBlockId, from: MirBlockId, join: MirBlockId) -> Vec<Fact> {
        let mut facts = self.edge_facts(from, join);
        let mut current = from;
        let mut next = None;

        loop {
            let added = &known.blocks[block_index(current)];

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
                return facts;
            }

            facts.extend_from_slice(&added.start);

            next = Some(current);
            current = self.dominator(current);
        }
    }

    /// Returns the condition a pattern test of `subject` checks. Shape tests say nothing a proof reads.
    fn pattern_test(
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

                let absent =
                    ConstantValueData::new(self.constants.unborrowed_type(ty), ConstantValueKind::NullableAbsent);

                let operator = if predicate == MirPatternPredicate::NullablePresent {
                    BoundOperator::NotEqual
                } else {
                    BoundOperator::Equal
                };

                (
                    operator,
                    ExecutionCondition::new(ExecutionConditionKind::Literal(Arc::new(absent))),
                )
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
/// some of them holds under the path conditions of those. `paths` counts the path conditions.
pub(super) fn join(alternatives: impl IntoIterator<Item = Vec<Fact>>, paths: &mut u32) -> Vec<Fact> {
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

    let first = *paths;
    let taken = |alternative| ExecutionCondition::new(ExecutionConditionKind::JoinPath(first + alternative));

    let all = usize::try_from(count).expect("the alternatives of a body fit in usize");
    let mut facts = Vec::with_capacity(held.len() + 1);
    let mut guarded = false;

    for ((condition, holds), holding) in held {
        if holding.len() == all {
            facts.push((condition, holds));

            continue;
        }

        let mut parts = vec![not(ExecutionCondition::operation(
            BoundOperator::LogicalOr,
            holding.into_iter().map(taken).collect(),
        ))];

        parts.push(if holds {
            condition
        } else {
            not(condition)
        });

        facts.push((ExecutionCondition::operation(BoundOperator::LogicalOr, parts), true));

        guarded = true;
    }

    if guarded {
        facts.push((
            ExecutionCondition::operation(BoundOperator::LogicalOr, (0..count).map(taken).collect()),
            true,
        ));

        *paths += count;
    }

    facts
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

fn not(condition: ExecutionCondition) -> ExecutionCondition {
    ExecutionCondition::operation(BoundOperator::LogicalNot, vec![condition])
}
