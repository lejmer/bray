use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use bray_bound_tree::BoundOperator;
use bray_ir::MirOperand;
use bray_symbols::{ConstantTermId, SemanticValueStoreError, SymbolOrdinal};

use super::find::{BodyPremises, Fact, KnownFacts};
use super::inputs::BodyInput;
use super::paths::join;
use crate::body::callees::visit_parts;
use crate::body::completion::completion_at;
use crate::body::dataflow::BodyLocation;
use crate::body::facts::block_index;
use crate::execution_guarantees::{ConditionEncoder, ValueName};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a body establishes wherever it completes normally.
pub(in crate::body) struct Established {
    /// Conditions over the inputs and the result.
    pub(in crate::body) conditions: Vec<ConstantTermId>,
    /// Whether the body can change what its inputs lead to.
    pub(in crate::body) changes_inputs: bool,
}

impl BodyPremises<'_> {
    /// Returns what the body establishes wherever it completes normally, in a form that callers read.
    pub(in crate::body) fn established(
        &self,
        known: &KnownFacts,
        inputs: &[BodyInput],
        encoder: &mut ConditionEncoder<'_>,
    ) -> Result<Established, SemanticValueStoreError> {
        let required = self.entry_facts()?.into_iter().collect::<HashSet<_>>();

        let (reached, known) = self.reached_by_results(known, inputs)?;

        let mut completions = Vec::new();
        let mut changes_inputs = false;

        for block in self.facts.order() {
            self.terms.visit_block(*block, |location, terms| {
                let Some(completion) = completion_at(self.unit, location) else {
                    return;
                };

                let mut facts = Vec::new();

                self.visit_start_facts(&known.blocks, *block, &mut |fact: &Fact| facts.push(fact.clone()));

                for operation in &known.blocks[block_index(*block)].operations {
                    facts.extend(operation.holding(true).cloned());
                }

                for (position, input) in inputs.iter().enumerate() {
                    let held = input.completed(terms);

                    if held != input.entry {
                        changes_inputs = true;

                        facts.push((ExecutionCondition::value_alias(argument(position), held), true));
                    }
                }

                if let Some(result) = completion.result {
                    let held = self.declared_result(terms.observed(result));
                    let reached = reached.get(&location);

                    // Values with one owner contain the same, so a caller needs only that they have one.
                    let result = reached
                        .into_iter()
                        .cloned()
                        .chain(reached.is_none_or(|reached| reached.without_owners() != held).then_some(held));

                    facts.extend(
                        result.map(|result| (ExecutionCondition::value_alias(argument(inputs.len()), result), true)),
                    );
                }

                // The caller already knows what it had to establish.
                facts.retain(|fact| !required.contains(fact) && !fact.0.contains_unknown());

                completions.push(facts);
            });
        }

        let before = inputs.iter().map(|input| &input.entry).collect::<HashSet<_>>();
        let facts = informative(join(completions, known.paths).0, &before);
        let mut conditions = Vec::with_capacity(facts.len());

        for (condition, holds) in facts {
            let condition = if holds {
                condition
            } else {
                ExecutionCondition::operation(BoundOperator::LogicalNot, vec![condition])
            };

            conditions.extend(encoder.encode(&condition)?);
        }

        conditions.extend(encoder.built()?);

        Ok(Established { conditions, changes_inputs })
    }

    /// Returns which values of the body the result reaches wherever the body completes normally with a borrow, and what
    /// is known with what it says about those values.
    fn reached_by_results<'known>(
        &self,
        known: &'known KnownFacts,
        inputs: &[BodyInput],
    ) -> Result<(HashMap<BodyLocation, ExecutionCondition>, Cow<'known, KnownFacts>), SemanticValueStoreError> {
        let mut results = Vec::new();

        for block in self.facts.order() {
            let operations = self.block(*block).operations().iter().copied();

            let locations = operations
                .map(BodyLocation::Operation)
                .chain([BodyLocation::Terminator(*block)]);

            for location in locations {
                let Some(result) = completion_at(self.unit, location).and_then(|completion| completion.result) else {
                    continue;
                };

                // A constant belongs to no value of the body.
                let ty = match result {
                    MirOperand::Value(_) | MirOperand::Copy(_) | MirOperand::Move(_) => self.unit.operand_type(result),
                    _ => None,
                };

                if ty.is_some_and(|ty| self.terms.carries_references(ty)) {
                    results.push((location, result));
                }
            }
        }

        if results.is_empty() {
            return Ok((HashMap::new(), Cow::Borrowed(known)));
        }

        let owners = self.terms.of_owners();

        let reached = results
            .into_iter()
            .map(|(location, result)| (location, self.declared_result(owners.observed_at(location, result)).as_owner()))
            .filter(|(_, reached)| reached.names_owner() && !reached.contains_unknown())
            .collect::<HashMap<_, _>>();

        let is_input = |name: &ExecutionCondition| inputs.iter().any(|input| input.entry == name.without_owners());
        let mut is_part_of_input = true;

        for value in reached.values() {
            visit_parts(value, &mut |part| {
                is_part_of_input &= !matches!(part.kind(), ExecutionConditionKind::BodyOwner(..)) || is_input(part);
            });
        }

        // Most bodies return a borrow of an input, and then nothing else says more.
        if is_part_of_input {
            return Ok((reached, Cow::Borrowed(known)));
        }

        let edges = self
            .facts
            .order()
            .iter()
            .filter(|block| self.facts.entry_count(**block) > 1)
            .filter_map(|block| Some((*block, self.owner_edges(&owners, *block)?)))
            .collect();

        let calls = self.owners_of_calls(&owners, |_, _| false);

        Ok((reached, Cow::Owned(self.with_owners(known, &calls, &edges)?)))
    }
}

/// Returns the name that the conditions for callers give an input, or the result after the last one.
pub(super) fn argument(position: usize) -> ExecutionCondition {
    let position = SymbolOrdinal::new(u32::try_from(position).expect("the inputs of a callable fit in u32"));

    ExecutionCondition::new(ExecutionConditionKind::Input(ValueName::argument(position)))
}

/// The values and path conditions that a fact speaks of and that mean nothing outside the body.
struct Names {
    values: Vec<ExecutionCondition>,
    paths: Vec<ExecutionCondition>,
    /// Whether the fact also speaks of an input or the result.
    is_open: bool,
}

/// Leaves out the facts that tell a caller nothing about the inputs and the result.
fn informative(facts: Vec<Fact>, inputs: &HashSet<&ExecutionCondition>) -> Vec<Fact> {
    let mut facts = facts
        .into_iter()
        .map(|fact| {
            let names = Names::of(&fact.0, inputs);

            (fact, names)
        })
        .collect::<Vec<_>>();

    // A name that only one condition gives a meaning can always have that meaning, so the condition says nothing.
    loop {
        let mut uses = HashMap::<_, usize>::new();

        for name in facts.iter().flat_map(|(_, names)| names.values.iter().chain(&names.paths)) {
            *uses.entry(name.clone()).or_default() += 1;
        }

        let before = facts.len();

        facts.retain(|((condition, holds), _)| !*holds || !can_always_hold(condition, &uses));

        if facts.len() == before {
            break;
        }
    }

    let mut connected = HashSet::new();
    let mut found = Vec::new();

    loop {
        let next = facts.extract_if(.., |(_, names)| names.connect(&connected)).collect::<Vec<_>>();

        if next.is_empty() {
            return found;
        }

        for (fact, names) in next {
            connected.extend(names.values.into_iter().chain(names.paths));
            found.push(fact);
        }
    }
}

impl Names {
    fn of(condition: &ExecutionCondition, inputs: &HashSet<&ExecutionCondition>) -> Self {
        let mut names = Self {
            values: Vec::new(),
            paths: Vec::new(),
            is_open: false,
        };

        visit_parts(condition, &mut |part| match part.kind() {
            ExecutionConditionKind::JoinPath(_) => names.paths.push(part.clone()),
            // What a value contains and whose it is go by one name.
            ExecutionConditionKind::BodyValue(..) | ExecutionConditionKind::BodyOwner(..) => {
                let name = part.without_owners();

                if inputs.contains(&name) {
                    names.is_open = true;
                } else {
                    names.values.push(name);
                }
            }
            ExecutionConditionKind::Input(_) => names.is_open = true,
            _ => {}
        });

        names
    }

    /// Whether the fact has to do with the inputs and the result, given the names that other such facts speak of.
    fn connect(&self, connected: &HashSet<ExecutionCondition>) -> bool {
        self.is_open
            || match (&*self.values, &*self.paths) {
                ([], []) => true,
                ([], paths) => paths.iter().any(|path| connected.contains(path)),
                (values, _) => values.iter().any(|value| connected.contains(value)),
            }
    }
}

/// Whether a condition holds for some value of a name that no other condition speaks of.
fn can_always_hold(condition: &ExecutionCondition, uses: &HashMap<ExecutionCondition, usize>) -> bool {
    let is_free = |name: &ExecutionCondition| uses.get(&name.without_owners()) == Some(&1);

    match condition.kind() {
        ExecutionConditionKind::Operation(BoundOperator::LogicalOr, sides) => {
            sides.iter().any(|side| can_always_hold(side, uses))
        }
        ExecutionConditionKind::ValueAlias(left, right) => {
            let names = |name: &ExecutionCondition, value: &ExecutionCondition| {
                let mut recursive = false;

                visit_parts(value, &mut |part| recursive |= part == name);

                is_free(name) && !recursive
            };

            names(left, right) || names(right, left)
        }
        ExecutionConditionKind::JoinPath(_) => is_free(condition),
        ExecutionConditionKind::Operation(BoundOperator::LogicalNot, sides) => {
            matches!(sides[0].kind(), ExecutionConditionKind::JoinPath(_)) && is_free(&sides[0])
        }
        _ => false,
    }
}
