use std::collections::HashMap;

use bray_symbols::{ConstantTermId, SemanticValueStoreError};

use super::model::{Goal, TrustedConditions};
use crate::ExecutionCondition;
use crate::flow::completion::completion_at;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::find::BodyPremises;
use crate::flow::known::inputs::BodyInput;
use crate::flow::known::storages::NamedInputs;
use crate::flow::terms::BodyTerms;

/// The places where a body completes normally, and what the conditions of its declaration speak of there.
pub(in crate::flow::known) struct Completions {
    /// What each input held when the body started, by what it contains and by its owner.
    pub(super) entry: Vec<ExecutionCondition>,
    owned_entry: Vec<ExecutionCondition>,
    pub(super) points: Vec<CompletionPoint>,
}

/// One place where a body completes normally, with what its inputs and then its result hold there.
pub(super) struct CompletionPoint {
    location: BodyLocation,
    contents: Vec<ExecutionCondition>,
    owned: Vec<ExecutionCondition>,
}

impl CompletionPoint {
    /// Returns the result, by what it contains and by its owner.
    pub(super) fn result(&self) -> [&ExecutionCondition; 2] {
        [&self.contents, &self.owned].map(|values| values.last().expect("the result comes last"))
    }
}

impl Completions {
    pub(in crate::flow::known) fn of(premises: &BodyPremises<'_>, owners: &BodyTerms<'_>) -> Self {
        let (entry, contents) = completed_values(premises, premises.terms);

        let (owned_entry, owned) = completed_values(premises, owners);

        let points = contents
            .into_iter()
            .zip(owned)
            .map(|((location, contents), (_, owned))| CompletionPoint { location, contents, owned })
            .collect();

        Self { entry, owned_entry, points }
    }

    /// Returns what the conditions of the declaration speak of at each completion.
    pub(in crate::flow::known) fn inputs(&self) -> impl Iterator<Item = (BodyLocation, NamedInputs<'_>)> {
        self.points.iter().map(|point| {
            let inputs = NamedInputs {
                contents: &point.contents,
                entry: Some(&self.entry),
                named: &point.owned,
                named_entry: Some(&self.owned_entry),
            };

            (point.location, inputs)
        })
    }

    /// Returns a goal for each of some conditions at each completion, in this order. A condition that nothing expresses
    /// can't be reached.
    pub(super) fn goals(
        &self,
        conditions: &TrustedConditions<'_, '_>,
        required: &[Option<ConstantTermId>],
    ) -> Result<Vec<Goal>, SemanticValueStoreError> {
        let mut goals = Vec::with_capacity(self.points.len() * required.len());

        for CompletionPoint { location, contents, owned } in &self.points {
            for condition in required {
                let required = match condition {
                    Some(condition) => conditions
                        .parts_of(*condition, (contents, Some(&self.entry)), (owned, Some(&self.owned_entry)))?
                        .into_iter()
                        .map(|(condition, _)| condition)
                        .collect(),
                    None => vec![ExecutionCondition::unknown()],
                };

                goals.push(Goal {
                    location: *location,
                    required,
                    evidence: Vec::new(),
                    value: None,
                    assumed: None,
                });
            }
        }

        Ok(goals)
    }

    /// Returns what the author of a trusted declaration vouches for at each completion: its trusted promises there.
    pub(super) fn vouched(
        &self,
        conditions: &TrustedConditions<'_, '_>,
        promised: &[ConstantTermId],
    ) -> Result<HashMap<BodyLocation, Vec<ExecutionCondition>>, SemanticValueStoreError> {
        let mut vouched = HashMap::new();

        for CompletionPoint { location, contents, owned } in &self.points {
            let mut held = Vec::new();

            for condition in promised {
                let parts =
                    conditions.parts_of(*condition, (contents, Some(&self.entry)), (owned, Some(&self.owned_entry)))?;

                held.extend(parts.into_iter().map(|(condition, _)| condition));
            }

            vouched.insert(*location, held);
        }

        Ok(vouched)
    }
}

/// Returns what each input held when the body started, and at each completion what the inputs and then the result hold.
fn completed_values(
    premises: &BodyPremises<'_>,
    terms: &BodyTerms<'_>,
) -> (Vec<ExecutionCondition>, Vec<(BodyLocation, Vec<ExecutionCondition>)>) {
    let inputs = BodyInput::of(premises.unit, terms, &premises.clauses);
    let mut found = Vec::new();

    for block in premises.facts.order() {
        terms.visit_block(*block, |location, terms| {
            let Some(completion) = completion_at(premises.unit, location) else {
                return;
            };

            let result = completion.result.map_or_else(ExecutionCondition::unknown, |result| {
                premises.declared_result(terms.observed(result))
            });

            let values = inputs.iter().map(|input| input.completed(terms)).chain([result]);

            found.push((location, values.collect()));
        });
    }

    (inputs.into_iter().map(|input| input.entry).collect(), found)
}
