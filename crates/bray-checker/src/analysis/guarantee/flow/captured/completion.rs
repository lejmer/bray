use bray_bound_tree::{BoundExecutionSite, StorageMutation, StorageValueDestination};

use super::super::super::state::ExecutionState;
use super::super::model::ExecutionFlowDomain;
use crate::{CheckerRequestContext, ExecutionCondition};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn complete_entry_outputs(
        &self,
        state: &mut ExecutionState,
        (source, publication): (Option<BoundExecutionSite>, BoundExecutionSite),
        result: &ExecutionCondition,
        entry: &crate::ExecutionCallEvidence,
        mut finish: impl FnMut(
            &mut ExecutionState,
            ExecutionCondition,
            Option<&crate::execution_guarantees::ExecutionOutput>,
        ) -> ExecutionCondition,
    ) -> Option<ExecutionCondition> {
        let outputs = &entry.outputs;

        if outputs.0.is_empty() {
            return Some(finish(state, result.clone(), None));
        }

        let mut feasible = outputs.0.iter().filter_map(|row| {
            let guard = row.guard.bind(entry, result);

            self.admits_output(&state.assumptions, entry, result, &guard, &row.ownership)
                .then_some((row, guard))
        });

        let first = feasible.next()?;
        let computation = result.owner_identity();

        // A const computation describes the data of its result. Every completed row supplies that same data.
        let computes = matches!(computation.kind(), crate::ExecutionConditionKind::Call(_, _, _, _, returned)
            if returned.is_none_or(|returned| !returned.is_reference))
            && (result == computation
                || result.observation_kind() == Some(crate::execution_guarantees::ExecutionObservationKind::Scalar));

        // Completed rows replace a returned reference with its actual referent.
        // The invocation's own term still describes that referent's data.
        let referent = publication
            .expression()
            .and_then(|expression| self.observed_call_result(state, expression))
            .and_then(|observed| observed.current_referent().cloned())
            .filter(|referent| {
                matches!(referent.kind(), crate::ExecutionConditionKind::Call(_, _, _, _, Some(returned))
                if returned.is_reference)
            });

        let mut complete =
            |branch: &mut ExecutionState,
             (row, guard): (&crate::execution_guarantees::ExecutionOutput, ExecutionCondition)| {
                let value = self.complete_output_row(
                    branch,
                    source.map(|site| (site, entry)),
                    publication,
                    result.clone(),
                    row,
                    guard,
                );

                // The completed row supplies the data that a const computation describes, as its result
                // or as the referent of its returned reference.
                let computed = if computes {
                    Some((computation, value.computed_value()))
                } else {
                    referent
                        .as_ref()
                        .zip(value.current_referent())
                        .map(|(computation, referent)| (computation, referent.computed_value()))
                };

                if let Some((computation, observed)) = computed
                    && observed != computation
                    && !observed.is_unknown()
                    && !observed.is_reference()
                    && !computation.observes_live(None)
                    && !observed.observes_live(None)
                {
                    ExecutionCondition::value_alias(computation.clone(), observed.clone())
                        .assume(true, &mut branch.assumptions);
                }

                // On this row the const call's returned reference is the reached reference,
                // so trusted facts about the call's referent hold for that same referent.
                if let Some((call, reached)) = referent.as_ref().zip(value.current_referent())
                    && call != reached
                    && !reached.is_unknown()
                {
                    let snapshots = std::collections::BTreeMap::from([(call.clone(), reached.clone())]);

                    let carried = branch
                        .trusted_assumptions
                        .iter()
                        .filter_map(|(fact, holds)| {
                            let rewritten = fact.with_snapshots(&snapshots);

                            (&rewritten != fact).then_some((rewritten, *holds))
                        })
                        .collect::<Vec<_>>();

                    for (fact, holds) in carried {
                        fact.assume(holds, &mut branch.trusted_assumptions);
                    }
                }

                finish(branch, value, Some(row))
            };

        let Some(last) = feasible.next_back() else {
            return Some(complete(state, first));
        };

        let expression = publication
            .expression()
            .expect("normal call outcomes retain their publishing expression");

        let mut completed = state.clone();
        let mut value = complete(&mut completed, first);

        for row in feasible {
            let mut branch = state.clone();
            let incoming = complete(&mut branch, row);

            value = super::super::merge_returned(&mut completed, &branch, &value, &incoming, result, expression, None);
        }

        let incoming = complete(state, last);

        value = super::super::merge_returned(&mut completed, state, &value, &incoming, result, expression, None);

        *state = completed;

        // Each row's data equals the computation on that row's path, so the joined data is the computation.
        // Each row's reached referent is the const call's referent on that row's path, so the joined
        // reference reaches that referent.
        if computes || referent.is_some() && result.current_referent() == referent.as_ref() {
            value = result.clone();
        }

        Some(value)
    }

    fn complete_output_row(
        &self,
        state: &mut ExecutionState,
        admitted: Option<(BoundExecutionSite, &crate::ExecutionCallEvidence)>,
        publication: BoundExecutionSite,
        mut result: ExecutionCondition,
        row: &crate::execution_guarantees::ExecutionOutput,
        guard: ExecutionCondition,
    ) -> ExecutionCondition {
        if admitted.is_some_and(|(site, _)| site == publication)
            && let Some(entry) = state.admitted_call_mut(publication)
        {
            entry.outputs = crate::execution_guarantees::ExecutionOutputs(
                [crate::execution_guarantees::ExecutionOutput {
                    guard: crate::execution_guarantees::OutputGuard::Bound(guard.clone()),
                    ..row.clone()
                }]
                .into(),
            );
        }

        guard.assume(true, &mut state.assumptions);

        for (destination, value) in &row.writes {
            let value = value.clone();

            if *destination == StorageValueDestination::Result {
                result = value.with_producer(result);
            } else {
                let value = self.complete_captured_references(state, StorageMutation::Operation(publication), value);

                self.publish_captured_output(state, publication, destination, value);
            }
        }

        result
    }

    /// Refreshing a reached view does not change the actual enclosing owner's lineage.
    pub(in crate::analysis) fn complete_captured_references(
        &self,
        state: &mut ExecutionState,
        mutation: StorageMutation,
        value: ExecutionCondition,
    ) -> ExecutionCondition {
        let refreshed = self.refresh_captured_references(state, value.clone(), Some(mutation));

        if refreshed != value {
            let ownership = state.owned_result(&value);

            state.owned_results.insert(refreshed.clone(), ownership);
        }

        refreshed
    }

    /// A captured descriptor survives its old slot. Its reached data observes current memory.
    pub(in crate::analysis::guarantee) fn refresh_captured_references(
        &self,
        state: &ExecutionState,
        value: ExecutionCondition,
        completed: Option<StorageMutation>,
    ) -> ExecutionCondition {
        let mut refreshed = value.clone();

        let unchanged = matches!(completed, Some(StorageMutation::Operation(site))
            if state.admitted_call(site).is_some_and(|entry| entry.storage_unchanged));

        for (path, kind) in value.captured_observations() {
            let bray_bound_tree::StorageObservationKind::Reference(ty) = kind else {
                continue;
            };

            let bray_symbols::TypeData::Borrow { target: ty, .. } = *self.request.semantic_values().type_data(ty)
            else {
                continue;
            };

            let descriptor = path.iter().copied().fold(value.clone(), ExecutionCondition::project);

            if !descriptor.is_reference() {
                continue;
            }

            let Some(storage) = descriptor.inline_captured_storage() else {
                continue;
            };

            let reached = storage
                .known_address()
                .and_then(|target| self.current_captured_target_value(state, target, ty, storage.enclosing_view(ty)));

            let reached = match (reached, completed) {
                (Some(reached), _) => reached,
                // An unchanged transition preserves even an abstract referent.
                (None, Some(_)) if unchanged => continue,
                (None, Some(mutation)) => {
                    ExecutionCondition::post_state(mutation, descriptor.owner_identity().clone().into_referent())
                }
                (None, None) => continue,
            };

            if descriptor.current_referent() != Some(&reached) {
                refreshed = refreshed.with_component(&path, descriptor.with_referent(reached));
            }
        }

        refreshed
    }
}
