use bray_bound_tree::{
    AsyncCleanupPhases, StorageAccessId, StorageCleanupAction, StorageCleanupActionKind, StorageMutation,
};

use super::plan::Step;
use super::selection::ReplacementPath;
use super::transition::{CleanupMutation, CleanupObservation, CleanupReplay, CleanupTransition, Observer};
use crate::analysis::guarantee::{ExecutionFlowDomain, ExecutionState};
use crate::analysis::outcomes::CleanupProgress;
use crate::{CheckerRequestContext, ExecutionCallEvidence};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    fn published_cleanup(&self) -> &bray_bound_tree::StorageFlow {
        self.checked_body
            .expect("execution cleanup consumes checked body semantics")
            .storage_flow()
    }

    pub(super) fn apply_published_cleanup(&self, state: &mut ExecutionState, mutation: StorageMutation) {
        if let Some(completion) = self.apply_published_cleanup_effects(state, mutation) {
            self.refresh_storage_observations(state, completion.references());
        }
    }

    fn apply_published_cleanup_effects<'a>(
        &'a self,
        state: &mut ExecutionState,
        mutation: StorageMutation,
    ) -> Option<&'a bray_bound_tree::StorageCompletion> {
        let flow = self.published_cleanup();

        state.retire_captured_storage(
            flow.capture_retirements(mutation, bray_bound_tree::StorageValueBoundary::Execution),
        );

        self.invalidate_observations(
            state,
            mutation,
            flow.outcome_mutation(mutation)
                .unwrap_or_else(|| panic!("selected cleanup {mutation:?} has no checked transition")),
        );

        flow.completion(mutation)
    }

    pub(super) fn cleanup_action_reached(&self, action: StorageCleanupAction) -> bool {
        let flow = self.published_cleanup();

        flow.outcome_mutation(StorageMutation::Cleanup(action)).is_some()
            || flow.cleanup_outcomes(action).next().is_some()
            || flow.cleanup_failures(action).next().is_some()
    }

    pub(super) fn replay_cleanup_action(
        &self,
        state: &mut ExecutionState,
        action: StorageCleanupAction,
        remaining: &[StorageAccessId],
        invocation: Option<(&ExecutionCallEvidence, &bray_symbols::DependencyContractTemplateData)>,
        observe: &mut Option<&mut Observer<'_>>,
    ) -> Option<bray_bound_tree::StorageCompletion> {
        let flow = self.published_cleanup();

        if let Some(observe) = observe {
            for (mutation, _) in flow.cleanup_failures(action) {
                let StorageMutation::CleanupFailure { kind, row, .. } = mutation else {
                    unreachable!("checked fault iterator has one action's failures");
                };

                let Some(remainder) = flow
                    .cleanup_remainders(mutation)
                    .find(|remainder| remainder.accesses.as_ref() == remaining)
                else {
                    continue;
                };

                let mut failed = state.clone();

                if invocation.is_some_and(|(evidence, _)| !self.assume_cleanup_failure(&mut failed, evidence, row)) {
                    continue;
                }

                if let Some((entry, _)) = invocation {
                    self.replay_lifecycle_completion(&mut failed, mutation, entry);
                } else {
                    self.apply_published_cleanup(&mut failed, mutation);
                }

                failed.cleanup = Some(CleanupProgress::during(state.cleanup.as_ref(), kind, remainder.clone()));

                observe(CleanupObservation::Continuation(Box::new(failed)));
            }
        }

        let normal = StorageMutation::Cleanup(action);

        if flow.outcome_mutation(normal).is_some() {
            let completion = flow.completion(normal).cloned().unwrap_or_default();

            self.apply_published_cleanup(state, normal);

            return Some(completion);
        }

        let (entry, contract) = invocation?;

        let mut rows = flow.cleanup_outcomes(action).filter_map(|(mutation, row)| {
            let outcome = &contract.captured_values()[row];

            self.cleanup_normal_guard(state, entry, outcome).map(|guard| {
                let completion = flow.completion(mutation).cloned().unwrap_or_default();

                (mutation, guard, completion)
            })
        });

        let first = rows.next()?;

        let apply = |state: &mut ExecutionState, mutation, guard| {
            self.assume_cleanup_guard(state, guard);
            self.replay_lifecycle_completion(state, mutation, entry);
        };

        let (mutation, guard, mut completion) = first;

        let Some(second) = rows.next() else {
            drop(rows);
            apply(state, mutation, guard);

            return Some(completion);
        };

        let mut first_branch = state.clone();

        apply(&mut first_branch, mutation, guard);

        let mut merged = Some(first_branch);

        for (mutation, guard, incoming) in std::iter::once(second).chain(rows) {
            let mut branch = state.clone();

            apply(&mut branch, mutation, guard);
            completion.merge(&incoming);

            super::super::flow::merge_execution(
                &mut merged,
                &Some(branch),
                super::super::flow::ExecutionJoin::Boundary,
            );
        }

        *state = merged.expect("a reached cleanup row supplies the next execution state");

        Some(completion)
    }

    fn replay_lifecycle_completion(
        &self,
        state: &mut ExecutionState,
        mutation: StorageMutation,
        entry: &ExecutionCallEvidence,
    ) {
        use bray_bound_tree::{StorageValueBoundary, StorageValueDestination};

        let flow = self.published_cleanup();
        let completion = flow.completion(mutation);

        let publication = completion.and_then(|completion| {
            let (input, transition) = completion.lifecycle_receiver()?;

            let mut values = self.bind_cleanup_receiver_outputs(state, entry, mutation, input, transition);

            let retirements = flow.capture_retirements(mutation, StorageValueBoundary::Execution);

            if !retirements.is_empty() {
                let mut retire = crate::ExecutionCondition::retiring_storage(retirements);

                for value in values.values_mut() {
                    *value = retire(value);
                }
            }

            Some((completion, values))
        });

        self.apply_published_cleanup_effects(state, mutation);

        if let Some((completion, mut values)) = publication {
            for (destination, snapshot) in completion.publications() {
                let StorageValueDestination::Current { target, ty, .. } = destination else {
                    unreachable!("lifecycle receiver publication changes current storage");
                };

                let Some(value) = values.remove(destination) else {
                    continue;
                };

                let value = self
                    .complete_captured_references(state, mutation, value)
                    .captured_value(snapshot.clone());

                self.publish_current_value(state, target, *ty, value);
            }
        }

        if let Some(completion) = completion {
            self.refresh_storage_observations(state, completion.references());
        }

        state.retire_captured_storage(flow.capture_retirements(mutation, StorageValueBoundary::Retirement));
    }

    pub(super) fn cancel_cleanup(
        &self,
        state: &mut ExecutionState,
        access: StorageAccessId,
        replacement: Option<ReplacementPath<'_>>,
        replay: &mut CleanupReplay<'_, '_, '_>,
    ) {
        let point = replay.point;

        let steps = self
            .disposal
            .steps
            .get(&access)
            .expect("selected cancellation has prepared cleanup parts");

        for (part, step) in steps
            .iter()
            .enumerate()
            .filter(|(_, step)| step.phases().includes_cancellation())
        {
            let mutation = StorageMutation::Cleanup(StorageCleanupAction {
                occurrence: point.kind().occurrence(),
                operation: point.id(),
                access,
                part,
                kind: StorageCleanupActionKind::Broadcast,
            });

            if replay.mutate.is_none() && self.published_cleanup().outcome_mutation(mutation).is_none() {
                continue;
            }

            let condition = self.cleanup_part_condition(
                state,
                step.selection(),
                |owner| replay.part_absent(access, part, AsyncCleanupPhases::Cancellation, owner),
                replacement,
            );

            let ty = match step {
                Step::Opaque { ty, .. } | Step::Lifecycle { ty, .. } => *ty,
            };

            let path = step.selection().target();

            let observe = &mut replay.observe;

            let completes = super::selection::select_cleanup(state, condition, &mut replay.mutate, |state, mutate| {
                if let Some(observe) = observe {
                    observe(CleanupObservation::Cancellation);
                }

                if let Some(mutate) = mutate {
                    let route = step.selection().route.as_ref();

                    let action = CleanupMutation::Opaque { ty, access, path, route, failures: &[] };

                    let mut completion = None;

                    mutate(CleanupTransition::Action(state, mutation, action, &mut completion))
                } else {
                    self.apply_published_cleanup(state, mutation);

                    true
                }
            });

            assert!(completes, "a cancellation broadcast has a continuation");
        }
    }
}
