use std::collections::HashSet;

use bray_bound_tree::StorageProjection;
use bray_symbols::{ConstantTermId, SemanticValueStoreError, TypeId};

use super::carriers::{follow, part_within};
use super::model::{Goal, TrustedConditions};
use crate::body::callees::visit_parts;
use crate::body::completion::completion_at;
use crate::body::dataflow::BodyLocation;
use crate::body::known::established::argument;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::known::inputs::BodyInput;
use crate::body::terms::BodyTerms;
use crate::execution_guarantees::{ConditionEncoder, ValueOrigin};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// A place where the body completes normally, with what its inputs and then its result hold there.
type Completed = (BodyLocation, Vec<ExecutionCondition>);

impl BodyPremises<'_> {
    /// Returns the trusted conditions about the result that hold wherever the body completes normally.
    ///
    /// What some evidence says about a part of the result is a candidate. It has to hold at each completion like the
    /// requirement of a call that gets the result there.
    pub(in crate::body) fn result_evidence(
        &self,
        known: &KnownFacts,
        boolean_type: TypeId,
    ) -> Result<Vec<ConstantTermId>, SemanticValueStoreError> {
        let owners = self.terms.of_owners();
        let mut conditions = TrustedConditions::find(self, known, &owners)?;

        if conditions.evidence.is_empty() {
            return Ok(Vec::new());
        }

        let inputs = BodyInput::of(self.unit, self.terms, &self.clauses);
        let owned_inputs = BodyInput::of(self.unit, &owners, &self.clauses);
        let entry = inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();
        let owned_entry = owned_inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();

        let completions = self.completions(self.terms, &inputs);
        let owned_completions = self.completions(&owners, &owned_inputs);
        let completions = completions.iter().zip(&owned_completions).collect::<Vec<_>>();

        let mut encoder = ConditionEncoder::for_body(self.constants, boolean_type, entry.iter().cloned());
        let mut candidates = Vec::new();

        for ((_, contents), (_, owned)) in &completions {
            let sources = ResultSources {
                contents: conditions.sources(contents.last().expect("the result comes last"), false),
                owned: conditions.sources(owned.last().expect("the result comes last"), true),
                result: argument(entry.len()),
            };

            for evidence in &conditions.evidence {
                let condition = sources.about_result(&evidence.condition);

                if speaks_of_result(&condition, &entry)
                    && let Some(candidate) = encoder.encode(&condition.without_owners())?
                    && !candidates.contains(&candidate)
                {
                    candidates.push(candidate);
                }
            }
        }

        if candidates.is_empty() {
            return Ok(candidates);
        }

        let calls = conditions.goals.len();

        for ((location, contents), (_, owned)) in &completions {
            for candidate in &candidates {
                let parts = conditions.parts_of(*candidate, (contents, Some(&entry)), (owned, Some(&owned_entry)))?;

                conditions.goals.push(Goal {
                    location: *location,
                    required: parts.into_iter().map(|(condition, _)| condition).collect(),
                    evidence: Vec::new(),
                });
            }
        }

        let (_, _, unproven) = conditions.prove_goals();

        let missing = unproven
            .into_iter()
            .filter_map(|goal| Some(goal.checked_sub(calls)? % candidates.len()))
            .collect::<HashSet<_>>();

        Ok((0..)
            .zip(candidates)
            .filter(|(position, _)| !missing.contains(position))
            .map(|(_, candidate)| candidate)
            .collect())
    }

    fn completions(&self, terms: &BodyTerms<'_>, inputs: &[BodyInput]) -> Vec<Completed> {
        let mut found = Vec::new();

        for block in self.facts.order() {
            terms.visit_block(*block, |location, terms| {
                if let Some(result) = completion_at(self.unit, location).and_then(|completion| completion.result) {
                    let inputs = inputs.iter().map(|input| input.completed(terms));

                    found.push((location, inputs.chain([terms.observed(result)]).collect()));
                }
            });
        }

        found
    }
}

impl TrustedConditions<'_, '_> {
    /// Returns the values that the result can come from, each with the part of the result that it becomes. Those are the
    /// result itself and what the paths into each merge bring for a part of it. `owned` says whether the result is a value
    /// with one owner here.
    fn sources(&self, result: &ExecutionCondition, owned: bool) -> Vec<Source> {
        let mut sources = vec![(result.clone(), Vec::new())];
        let mut next = 0;

        while let Some((held, part)) = sources.get(next).cloned() {
            next += 1;

            for (name, value) in self.edges.values().flatten().flat_map(|(_, values)| values) {
                if name.names_owner() != owned {
                    continue;
                }

                let value = value.without_owners();

                if let Some(path) = part_within(&held, &name.without_owners())
                    && sources.iter().all(|(known, _)| *known != value)
                {
                    sources.push((value, part.iter().copied().chain(path).collect()));
                }
            }
        }

        sources
    }
}

/// A value, and the part of the result that it becomes.
type Source = (ExecutionCondition, Vec<StorageProjection>);

/// The values that the result can come from, by what they contain and by their owner.
struct ResultSources {
    contents: Vec<Source>,
    owned: Vec<Source>,
    /// The name that callers give the result.
    result: ExecutionCondition,
}

impl ResultSources {
    /// Returns a condition with the result in place of each part of it that the condition speaks of.
    fn about_result(&self, condition: &ExecutionCondition) -> ExecutionCondition {
        let is_value = matches!(
            condition.kind(),
            ExecutionConditionKind::BodyValue(..)
                | ExecutionConditionKind::BodyOwner(..)
                | ExecutionConditionKind::Constructed(..)
                | ExecutionConditionKind::Tagged(..)
                | ExecutionConditionKind::Projection(..)
        );

        if is_value {
            let sources = if condition.names_owner() {
                &self.owned
            } else {
                &self.contents
            };

            let value = condition.without_owners();

            let found = sources.iter().find_map(|(source, part)| {
                let path = part_within(source, &value)?;

                Some(follow(&follow(&self.result, part), &path))
            });

            if let Some(found) = found {
                return found;
            }
        }

        condition.map_children(|part| self.about_result(part))
    }
}

/// Whether a condition speaks of the result, and otherwise only of what the inputs held when the body started.
fn speaks_of_result(condition: &ExecutionCondition, entry: &[ExecutionCondition]) -> bool {
    let mut has_result = false;
    let mut is_known = true;

    visit_parts(condition, &mut |part| match part.kind() {
        ExecutionConditionKind::BodyValue(..) | ExecutionConditionKind::BodyOwner(..) => {
            is_known &= entry.contains(&part.without_owners());
        }
        ExecutionConditionKind::JoinPath(_) | ExecutionConditionKind::Unknown => is_known = false,
        ExecutionConditionKind::Input(name) => has_result |= matches!(name.root, ValueOrigin::Argument(_)),
        _ => {}
    });

    has_result && is_known
}
