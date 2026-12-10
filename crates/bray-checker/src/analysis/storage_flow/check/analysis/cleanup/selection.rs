use std::borrow::Cow;
use std::sync::Arc;

use bray_bound_tree::{StorageCleanupAction, StorageCleanupActionKind, StorageEffectRow, StorageMutation, StoragePath};
use bray_symbols::DependencySubjectRoot;

use super::super::core::StorageFlowCollector;
use super::super::effect_rows::{EffectRows, SelectedEffectRows};
use super::apply::CleanupOperands;
use crate::CheckerRequestContext;
use crate::analysis::guarantee::{CleanupMutation, ExecutionState};
use crate::analysis::storage_flow::memory::{Effect, EffectOutcomes, State, Target};

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    fn opaque_cleanup_effects(
        &self,
        memory: &State,
        receiver: Option<&Target>,
        ty: bray_symbols::TypeId,
        task: Option<&crate::ExecutionDeferredValue>,
        inactive: bool,
        proof: &crate::execution_guarantees::ExecutionProof<'_>,
    ) -> Vec<Effect> {
        task.and_then(|frame| {
            if inactive {
                return self.inactive_frame_cleanup(memory, frame, proof);
            }

            super::super::effects::task_effects(frame.effects(proof), frame.cleanup_effects(true, proof)?)
                .map(|effects| effects.possible().to_vec())
        })
        .or_else(|| self.buffer_cleanup_effects(memory, receiver?, ty))
        .unwrap_or_else(|| memory.cleanup_effects(self.request.semantic_values(), receiver, ty))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn buffer_cleanup_effects(
        &self,
        memory: &State,
        receiver: &Target,
        ty: bray_symbols::TypeId,
    ) -> Option<Vec<Effect>> {
        let effects = self.input.buffer_cleanup_effects.get(&ty)?;
        let storage = &self.input.buffer_cleanup_storage[&ty];

        Some(self.resolve_cleanup_effects(memory, Some(receiver), false, effects, storage))
    }

    fn resolve_cleanup_effects(
        &self,
        memory: &State,
        receiver: Option<&Target>,
        receiver_borrow_reached: bool,
        effects: &[bray_symbols::DependencyStorageEffect],
        storage: &bray_bound_tree::BoundCallStorage,
    ) -> Vec<Effect> {
        let values = self.request.semantic_values();

        self.resolve_effects(
            memory,
            storage,
            (effects, None, None),
            || receiver.map(|target| (([]).into(), [target.clone()].into())),
            |subject, path, indirect| {
                let start = self.cleanup_subject_root(receiver, subject)?;

                if path.is_none() && !subject.projections().is_empty() {
                    return None;
                }

                let reached_receiver = receiver_borrow_reached
                    && subject.subject_root() == DependencySubjectRoot::Receiver
                    && subject.projections().is_empty();

                memory.reference_effect_targets(values, start, path, indirect && !reached_receiver)
            },
            |_, _, _, _| None,
        )
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn cleanup_subject_locations(
        &self,
        memory: &State,
        receiver: Option<&Target>,
        subject: &bray_symbols::DependencySubject,
        path: Option<&bray_bound_tree::StorageReferencePath>,
    ) -> Option<Vec<Target>> {
        let start = self.cleanup_subject_root(receiver, subject)?;

        if let Some(path) = path {
            memory.reference_locations(self.request.semantic_values(), start, path, None)
        } else {
            subject.projections().is_empty().then_some(vec![start])
        }
    }

    fn cleanup_subject_root(
        &self,
        receiver: Option<&Target>,
        subject: &bray_symbols::DependencySubject,
    ) -> Option<Target> {
        if subject.subject_root() == DependencySubjectRoot::Receiver {
            receiver.cloned()
        } else {
            self.static_location(&bray_symbols::DependencySubject::root(subject.subject_root()))
        }
    }

    pub(super) fn lifecycle_effects(
        &self,
        memory: &State,
        receiver: Option<&Target>,
        call: &crate::analysis::guarantee::LifecycleInvocation<'_>,
    ) -> (EffectOutcomes, EffectRows) {
        let storage = &self.input.lifecycle_storage[&call.lifecycle.call.callable];

        let receiver_borrow_reached =
            crate::representation::borrow_target_type(self.request.semantic_values(), call.lifecycle.call.receiver)
                .is_some();

        let mut selection = SelectedEffectRows::new(!call.contract.captured_values().is_empty());

        let mut guard = self.execution.call_guard(Some(call.entry), call.contract.captured_values());
        let mut possible = |row, term| guard(row, None, term).is_some();

        selection.select_failures(
            call.contract.failure_outcomes(),
            |row| call.entry.admits_failure(row),
            |_| true,
            &mut possible,
        );

        for (index, row, _) in &call.outcomes {
            selection.select_normal(*index, row, true, &mut possible);
        }

        selection.bind(call.contract.effect_outcomes(), |effect| {
            self.resolve_cleanup_effects(
                memory,
                receiver,
                receiver_borrow_reached,
                std::slice::from_ref(effect),
                storage,
            )
        })
    }

    pub(super) fn broadcast_cleanup_frames(
        &self,
        memory: &State,
        execution: &ExecutionState,
        identity: StorageMutation,
        operands: &CleanupOperands<'_>,
    ) -> (bool, bool, Vec<StoragePath>) {
        let broadcasts = matches!(
            identity,
            StorageMutation::Cleanup(StorageCleanupAction { kind: StorageCleanupActionKind::Broadcast, .. })
        );

        let task_path = operands.task_path.as_deref();

        let inactive_broadcast = operands.inactive_captures.is_some()
            && broadcasts
            && task_path.is_some_and(|path| memory.unexposed_storage(std::slice::from_ref(path), []).next().is_some());

        let frames = if broadcasts {
            task_path
                .into_iter()
                .flat_map(|path| self.unexposed_deferred_paths(memory, execution, path))
                .collect()
        } else {
            Vec::new()
        };

        (broadcasts, inactive_broadcast, frames)
    }

    pub(super) fn selected_cleanup_effects<'effects>(
        &self,
        memory: &State,
        execution: &ExecutionState,
        identity: StorageMutation,
        mutation: &CleanupMutation<'_>,
        operands: &'effects CleanupOperands<'_>,
    ) -> Option<Cow<'effects, [Effect]>> {
        match mutation {
            CleanupMutation::Unchanged => Some(Cow::Borrowed(&[])),
            CleanupMutation::Recovery => None,
            CleanupMutation::Opaque { ty, .. } => Some(Cow::Owned(self.opaque_cleanup_effects(
                memory,
                operands.receiver.as_ref(),
                *ty,
                operands.frame.as_deref(),
                operands.inactive,
                &execution.ordinary_proof(),
            ))),
            CleanupMutation::Lifecycle(_) => {
                let (outcomes, prefixes) = operands
                    .lifecycle_effects
                    .as_ref()
                    .expect("lifecycle outcomes share one admitted receiver");

                let effects = match identity {
                    StorageMutation::CleanupFailure { kind, row, .. } => row
                        .and_then(|row| prefixes.get(&StorageEffectRow::Abnormal(kind, row)))
                        .map_or_else(|| outcomes.failure(kind), Arc::as_ref),
                    StorageMutation::CleanupOutcome { row, .. } => prefixes[&StorageEffectRow::Normal(row)].as_ref(),
                    _ => outcomes.normal(),
                };

                Some(Cow::Borrowed(effects))
            }
        }
    }

    fn unexposed_deferred_paths(
        &self,
        memory: &State,
        execution: &crate::analysis::guarantee::ExecutionState,
        root: &bray_bound_tree::StoragePath,
    ) -> Vec<bray_bound_tree::StoragePath> {
        let mut pending = vec![(root.clone(), self.execution.storage_path_value(execution, root))];
        let mut frames = Vec::new();

        while let Some((path, value)) = pending.pop() {
            if value.is_reference() {
                continue;
            }

            if value.deferred_value().is_some()
                && memory.unexposed_storage(std::slice::from_ref(&path), []).next().is_some()
            {
                frames.push(path.clone());
            }

            for projection in value.component_projections() {
                if !bray_bound_tree::StorageProjection::remains_in_allocation(&[projection]) {
                    continue;
                }

                let mut child = path.clone();

                child.projections = path.projections.iter().copied().chain([projection]).collect();
                pending.push((child, value.clone().project(projection)));
            }
        }

        frames
    }
}
