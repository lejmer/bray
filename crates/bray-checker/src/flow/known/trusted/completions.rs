use std::collections::HashMap;

use bray_ir::{MirPlace, MirPlaceEffect, MirProjection, MirStorageKind, MirUnit};
use bray_symbols::{ConstantTermId, SemanticValueStoreError};

use super::model::{Goal, TrustedConditions};
use crate::ExecutionCondition;
use crate::flow::completion::completion_at;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::find::BodyPremises;
use crate::flow::known::inputs::BodyInput;
use crate::flow::known::storages::NamedInputs;
use crate::flow::terms::{BodyTerms, TermsAt};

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
        let entry = |terms| {
            let inputs = BodyInput::of(premises.unit, terms, &premises.clauses);

            inputs.into_iter().map(|input| input.entry).collect()
        };

        Self {
            entry: entry(premises.terms),
            owned_entry: entry(owners),
            points: points_where(premises, owners, |location, terms| {
                let completion = completion_at(premises.unit, location)?;

                Some(completion.result.map_or_else(ExecutionCondition::unknown, |result| {
                    premises.declared_result(terms.observed(result))
                }))
            }),
        }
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

    /// Returns what the author of a trusted declaration vouches for at each completion: its trusted promises there. They
    /// also cover cleanup that ends the result before the caller gets it, such as when the run is cancelled.
    pub(super) fn vouched(
        &self,
        conditions: &TrustedConditions<'_, '_>,
        owners: &BodyTerms<'_>,
        promised: &[ConstantTermId],
    ) -> Result<HashMap<BodyLocation, Vec<ExecutionCondition>>, SemanticValueStoreError> {
        let mut vouched = HashMap::new();

        let used = points_where(conditions.premises, owners, |location, terms| {
            let result = used_result(conditions.premises.unit, location)?;

            Some(conditions.premises.declared_result(terms.place(&result)))
        });

        for CompletionPoint { location, contents, owned } in used.iter().chain(&self.points) {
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

/// Returns each point where `result_at` finds a result, with what the inputs and then the result hold there.
fn points_where(
    premises: &BodyPremises<'_>,
    owners: &BodyTerms<'_>,
    result_at: impl Fn(BodyLocation, &TermsAt<'_>) -> Option<ExecutionCondition>,
) -> Vec<CompletionPoint> {
    let inputs = [premises.terms, owners].map(|terms| BodyInput::of(premises.unit, terms, &premises.clauses));
    let mut points = Vec::new();

    for block in premises.facts.order() {
        premises
            .terms
            .visit_block_with_owners(owners, *block, |location, contents, owned| {
                let values = |inputs: &[BodyInput], terms: &TermsAt<'_>| {
                    let result = result_at(location, terms)?;

                    Some(inputs.iter().map(|input| input.completed(terms)).chain([result]).collect())
                };

                if let (Some(contents), Some(owned)) = (values(&inputs[0], contents), values(&inputs[1], owned)) {
                    points.push(CompletionPoint { location, contents, owned });
                }
            });
    }

    points
}

/// Returns the storage that holds the result of the body on its way to the caller, where something uses it there: the
/// step that hands it over, or cleanup that ends it instead.
fn used_result(unit: &MirUnit, location: BodyLocation) -> Option<MirPlace> {
    let mut used = None;

    let mut visit = |storage, _: &[MirProjection], effect| {
        let data = unit.storage(storage).expect("an operation names storage of its body");

        if matches!(data.kind(), MirStorageKind::Return | MirStorageKind::FrameCompletion)
            && !matches!(effect, MirPlaceEffect::Initialize)
        {
            used = Some(MirPlace::new(storage, [], data.ty()));
        }
    };

    match location {
        BodyLocation::Operation(id) => {
            let operation = unit.operation(id).expect("a block lists operations of its body");

            operation.kind().for_each_place_effect(&mut visit);
        }
        BodyLocation::Terminator(block) => {
            let terminator = unit.block(block).expect("a location lies in its body").terminator();

            terminator.kind().for_each_place_effect(&mut visit);

            terminator
                .kind()
                .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
        }
    }

    used
}
