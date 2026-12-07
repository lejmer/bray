use crate::analysis::guarantee::CleanupMutation;
use crate::analysis::storage_flow::memory::Effect;
use bray_bound_tree::{
    StorageAccessId, StorageAccessPlan, StorageAccessPurpose, StorageCleanupAction, StorageCleanupActionKind,
    StorageCleanupRemainder, StorageMutation, StorageReplacementState,
};
use bray_symbols::DependencyFailureKind;
use std::sync::Arc;

use super::core::StorageFlowCollector;
use super::effect_rows::EffectRows;
use super::snapshot::ReplacementState;
use crate::CheckerRequestContext;
use crate::analysis::guarantee::{CleanupObservation, CleanupSelection, CleanupTransition, ExecutionState};
use crate::analysis::model::{AnalysisOperation, AnalysisOperationKind, AnalysisScopeExitPhase};
use crate::analysis::outcomes::CleanupProgress;
use crate::analysis::storage_flow::{
    memory::{EffectOutcomes, State, Target},
    model::StorageFlowState,
};

pub(super) struct CleanupOperands<'a> {
    pub(super) receiver: Option<Target>,
    pub(super) task_path: Option<std::borrow::Cow<'a, bray_bound_tree::StoragePath>>,
    pub(super) frame: Option<Arc<crate::ExecutionDeferredValue>>,
    pub(super) inactive: bool,
    pub(super) inactive_captures: Option<Vec<bray_symbols::TypeId>>,
    pub(super) lifecycle_effects: Option<(EffectOutcomes, EffectRows)>,
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(super) fn apply_cleanup(
        &mut self,
        state: &mut StorageFlowState,
        execution: &mut ExecutionState,
        point: &AnalysisOperation,
    ) -> std::collections::BTreeSet<bray_bound_tree::BorrowCapabilityId> {
        let operation = point.kind();
        let domain = self.execution;

        let scope_exit = match operation {
            AnalysisOperationKind::ScopeExit {
                scope,
                exit,
                phase: AnalysisScopeExitPhase::LifecycleResolution,
                ..
            } => Some(bray_bound_tree::StorageExitPoint::new(scope, exit)),
            _ => None,
        };

        let replacement = match operation {
            AnalysisOperationKind::Bound(bray_bound_tree::AnyBoundNodeId::Expression(expression))
            | AnalysisOperationKind::AssignmentInstall(expression) => self
                .storage
                .node_plans(expression.into())
                .find(|plan| plan.purpose() == StorageAccessPurpose::Assignment)
                .map(|plan| (expression, plan)),
            _ => None,
        };

        let destination = replacement.and_then(|(expression, plan)| {
            self.assignment_destination(&state.memory, expression, plan.access())?
                .address
                .single_location()
                .cloned()
        });

        let pending = CleanupProgress::resume(&mut state.cleanup, scope_exit, point.id());

        let selected = if let Some(remainder) = pending {
            Some(CleanupSelection {
                accesses: Some(remainder.accesses),
                after: Some(remainder.after),
                recoveries: Vec::new(),
                replacement: None,
            })
        } else if let AnalysisOperationKind::ScopeExit { scope, phase, .. } = operation {
            Some(domain.select_scope_cleanup(state, self.dependencies, scope, phase))
        } else {
            replacement.and_then(|(_, plan)| self.select_replacement(state, plan, destination.as_ref()))
        };

        let Some(mut selected) = selected else {
            return Default::default();
        };

        let displaced = destination
            .as_ref()
            .into_iter()
            .flat_map(|owner| state.held_value_loans(owner))
            .collect();

        let mut trusted = std::mem::take(&mut self.trusted);

        let publish = self.publish;
        let lifecycle = scope_exit.filter(|_| operation.is_normal_cleanup() || state.cleanup.is_some());
        let replacement = replacement.map(|(expression, plan)| (expression, plan.access()));

        selected.replacement = destination;

        if publish {
            self.exits.record_entry(point.id(), &selected);
        }

        let mut observe = |observation: CleanupObservation<'_>| {
            if let CleanupObservation::Invocation { lifecycle, proof, .. } = observation {
                trusted.cleanup(operation.node(), lifecycle, proof);
            }
        };

        let mut skipped = None;

        let mut mutate = |transition: CleanupTransition<'_>| {
            let (execution, identity, mutation, completion) = match transition {
                CleanupTransition::PartAbsent { access, part, phase, owner } => {
                    let absent = owner.is_some_and(|owner| state.is_path_absent(owner));

                    if publish {
                        self.exits
                            .record_part_absence(point.id(), selected.after, (access, part, phase), absent);
                    }

                    return absent;
                }
                CleanupTransition::BeginConditional(payloads) => {
                    let mut inactive = state.clone();

                    for payload in payloads {
                        inactive.initialization.mark_no_payload(payload);
                    }

                    assert!(skipped.replace(inactive).is_none(), "cleanup parts cannot nest a selection");

                    return true;
                }
                CleanupTransition::EndConditional { completes } => {
                    let inactive = skipped.take().expect("a conditional cleanup part retains its inactive state");

                    if completes {
                        state.merge(&inactive, crate::analysis::guarantee::ExecutionJoin::Boundary);
                    } else {
                        *state = inactive;
                    }

                    return true;
                }
                CleanupTransition::Defer(execution, remaining) => {
                    let mut continued = state.clone();

                    continued.execution = Some(execution.clone());
                    continued.cleanup = Some(CleanupProgress::defer(state.cleanup.as_ref(), remaining));
                    self.cleanup_continuations.push(continued);

                    return true;
                }
                CleanupTransition::Action(execution, identity, mutation, completion) => {
                    (execution, identity, mutation, completion)
                }
            };

            let mut operands = self.cleanup_operands(&state.memory, execution, &mutation, replacement);

            if let CleanupMutation::Lifecycle(call) = &mutation {
                operands.lifecycle_effects =
                    Some(self.lifecycle_effects(&state.memory, operands.receiver.as_ref(), call));
            }

            if (lifecycle.is_some() || replacement.is_some())
                && let (StorageMutation::Cleanup(action), Some(order)) = (identity, &selected.accesses)
                && action.kind != StorageCleanupActionKind::Broadcast
            {
                self.capture_cleanup_faults(
                    state, execution, operation, lifecycle, order, action, &mutation, &operands,
                );

                if let CleanupMutation::Lifecycle(call) = &mutation
                    && (!call.contract.normal_completion()
                        || (!call.contract.captured_values().is_empty() && call.outcomes.is_empty()))
                {
                    return false;
                }
            }

            let Some(reached) =
                self.apply_cleanup_outcomes(state, execution, operation, identity, &mutation, &operands)
            else {
                return false;
            };

            *completion = Some(reached);

            true
        };

        let completes = domain.transition_storage_cleanup(
            execution,
            point,
            &selected,
            publish.then_some(&mut observe as &mut crate::analysis::guarantee::Observer<'_>),
            &mut mutate,
        );

        state.reachable &= completes;

        if publish && matches!(operation, AnalysisOperationKind::ScopeExit { .. }) {
            self.exits.record_phase(point, state, selected);
        }

        self.trusted = trusted;

        displaced
    }

    fn select_replacement(
        &mut self,
        state: &StorageFlowState,
        plan: StorageAccessPlan,
        destination: Option<&Target>,
    ) -> Option<CleanupSelection> {
        let required = self.execution.replacement_cleanup_required(plan.access());

        if !required && !self.publish {
            return None;
        }

        let reached = ReplacementState::new(state, plan, self.storage, destination);
        let selected = required && !reached.recovered && reached.state != StorageReplacementState::Absent;

        if self.publish {
            self.record_replacement(plan, reached);
        }

        selected.then(|| CleanupSelection {
            accesses: Some([plan.access()].into()),
            recoveries: Vec::new(),
            after: None,
            replacement: None,
        })
    }

    fn cleanup_operands<'a>(
        &self,
        memory: &State,
        execution: &ExecutionState,
        mutation: &CleanupMutation<'a>,
        replacement: Option<(bray_bound_tree::BoundExpressionId, StorageAccessId)>,
    ) -> CleanupOperands<'a> {
        match mutation {
            CleanupMutation::Opaque { ty, access, path, route, .. } => {
                let receiver = self.cleanup_receiver(memory, *access, *route, replacement);

                let task_path = if replacement.is_some_and(|(_, destination)| destination == *access) {
                    receiver
                        .as_ref()
                        .filter(|target| target.is_exact())
                        .and_then(Target::value_observation_path)
                        .map(std::borrow::Cow::Owned)
                } else {
                    path.map(std::borrow::Cow::Borrowed)
                };

                let frame = task_path
                    .as_deref()
                    .and_then(|path| self.execution.deferred_cleanup_frame(execution, *ty, path));

                let inactive = crate::representation::type_representation(self.request, *ty)
                    == Some(bray_compiler_known::RepresentationRole::Future);

                let inactive_captures = frame
                    .as_ref()
                    .filter(|_| inactive)
                    .and_then(|frame| self.execution.inactive_frame_capture_types(execution, frame));

                CleanupOperands {
                    receiver,
                    task_path,
                    frame,
                    inactive,
                    inactive_captures,
                    lifecycle_effects: None,
                }
            }
            CleanupMutation::Lifecycle(call) => CleanupOperands {
                receiver: self.cleanup_receiver(memory, call.access, call.route, replacement),
                task_path: None,
                frame: None,
                inactive: false,
                inactive_captures: None,
                lifecycle_effects: None,
            },
            CleanupMutation::Unchanged | CleanupMutation::Recovery => CleanupOperands {
                receiver: None,
                task_path: None,
                frame: None,
                inactive: false,
                inactive_captures: None,
                lifecycle_effects: None,
            },
        }
    }

    fn apply_cleanup_outcomes(
        &mut self,
        state: &mut StorageFlowState,
        execution: &mut ExecutionState,
        operation: AnalysisOperationKind,
        identity: StorageMutation,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
    ) -> Option<bray_bound_tree::StorageCompletion> {
        let CleanupMutation::Lifecycle(call) = mutation else {
            return Some(self.apply_cleanup_action(state, execution, operation, identity, mutation, operands));
        };

        let StorageMutation::Cleanup(action) = identity else {
            unreachable!("normal lifecycle selection begins at the reached cleanup action");
        };

        if call.contract.captured_values().is_empty() {
            return Some(self.apply_cleanup_action(state, execution, operation, identity, mutation, operands));
        }

        let domain = self.execution;
        let mut rows = call.outcomes.iter().map(|(row, _, guard)| (*row, guard.clone()));

        let first = rows.next()?;

        let apply = |collector: &mut Self,
                     state: &mut StorageFlowState,
                     execution: &mut ExecutionState,
                     (row, guard): (usize, crate::ExecutionCondition)| {
            domain.assume_cleanup_guard(execution, guard);

            collector.apply_cleanup_action(
                state,
                execution,
                operation,
                StorageMutation::CleanupOutcome { action, row },
                mutation,
                operands,
            )
        };

        let Some(last) = rows.next_back() else {
            return Some(apply(self, state, execution, first));
        };

        let mut merged = state.clone();
        let mut first_execution = execution.clone();

        let mut completion = apply(self, &mut merged, &mut first_execution, first);

        merged.execution = Some(first_execution);

        for row in rows {
            let mut incoming = state.clone();
            let mut incoming_execution = execution.clone();

            let incoming_completion = apply(self, &mut incoming, &mut incoming_execution, row);

            completion.merge(&incoming_completion);
            incoming.execution = Some(incoming_execution);

            merged.merge(&incoming, crate::analysis::guarantee::ExecutionJoin::Boundary);
        }

        let last_completion = apply(self, state, execution, last);

        completion.merge(&last_completion);
        state.execution = Some(std::mem::take(execution));

        merged.merge(state, crate::analysis::guarantee::ExecutionJoin::Boundary);

        *execution = merged
            .execution
            .take()
            .expect("joined lifecycle outcomes retain their execution state");

        *state = merged;

        Some(completion)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a cleanup fault retains the reached action, schedule, and admitted state"
    )]
    fn capture_cleanup_faults(
        &mut self,
        state: &StorageFlowState,
        execution: &ExecutionState,
        operation: AnalysisOperationKind,
        exit: Option<bray_bound_tree::StorageExitPoint>,
        order: &[StorageAccessId],
        action: StorageCleanupAction,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
    ) {
        let (call, failures) = match mutation {
            CleanupMutation::Lifecycle(call) => (Some(call), DependencyFailureKind::ALL.as_slice()),
            CleanupMutation::Opaque { .. } if operands.inactive_captures.as_ref().is_some_and(Vec::is_empty) => return,
            CleanupMutation::Opaque { failures, .. } => (None, *failures),
            CleanupMutation::Unchanged | CleanupMutation::Recovery => return,
        };

        let mut remainder = None;

        for &kind in failures {
            let bound = call.and_then(|call| call.contract.failure_outcomes());

            let rows =
                bound
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(index, row)| {
                        (row.covers(kind) && call.is_some_and(|call| call.entry.admits_failure(index)))
                            .then_some(Some(index))
                    })
                    .chain(
                        (bound.is_none()
                            && !call.is_some_and(|call| {
                                kind == DependencyFailureKind::Panic
                                    && self.request.target_cannot_unwind(
                                        bray_bound_tree::BoundCallableTarget::Declaration(call.lifecycle.call.callable),
                                    )
                            }))
                        .then_some(None),
                    );

            for row in rows {
                let mut execution = execution.clone();

                if call.is_some_and(|call| !self.execution.assume_cleanup_failure(&mut execution, call.entry, row)) {
                    continue;
                }

                let remainder = remainder.get_or_insert_with(|| StorageCleanupRemainder::at(exit, order, action));
                let mut failure = state.clone();
                let identity = StorageMutation::CleanupFailure { action, kind, row };

                self.apply_cleanup_action(&mut failure, &mut execution, operation, identity, mutation, operands);

                if self.publish {
                    self.cleanup_remainders.entry(identity).or_default().insert(remainder.clone());
                }

                failure.cleanup = Some(CleanupProgress::during(state.cleanup.as_ref(), kind, remainder.clone()));
                failure.execution = Some(execution);

                self.cleanup_continuations.push(failure);
            }
        }
    }

    pub(super) fn collect_callable_cleanup(
        &mut self,
        expression: bray_bound_tree::BoundExpressionId,
    ) -> crate::CheckerQueryResult<(), C::UpstreamError> {
        let request = self.request;

        // A direct call checks its inputs at the call.
        let callee = request.view().expression_parent(expression).is_some_and(|parent| {
            matches!(request.view().expression(parent), Some(bray_bound_tree::BoundExpression::Call(call)) if call.callee() == expression)
        });

        let (instance, template, plain) = if let Some(bray_bound_tree::BoundExpression::AnonymousCallable(body)) =
            request.view().expression(expression)
        {
            (None, request.anonymous_result_dependencies(body.unit()), false)
        } else if let Some(bray_bound_tree::SemanticSelection::CallableReference(instance)) =
            self.execution.semantics.selections().expression(expression)
        {
            let plain = request
                .semantic_values()
                .generic_substitution_data(instance.substitution())
                .bindings()
                .is_empty();

            if plain && callee {
                return Ok(());
            }

            (
                Some(*instance),
                request.callable_result_dependencies(instance.definition().callable_symbol()),
                plain,
            )
        } else {
            return Ok(());
        };

        let template = crate::dependency::resolved_result_template(request, instance, template?, None)?;

        let parameters = match self
            .execution
            .semantics
            .types()
            .expression(expression)
            .map(|ty| request.semantic_values().type_data(ty.ty()))
        {
            Some(bray_symbols::TypeData::Callable(callable)) => callable.parameters().to_vec(),
            _ => Vec::new(),
        };

        let mut shapes = crate::asynchronous::CleanupShapeResolver::new(request);
        let mut checked = std::collections::BTreeMap::new();

        // A call through the value checks each future in its inputs that the call can see. A
        // value of a type parameter may later have any type, and the value cannot carry any other
        // input requirement, so only their types are checked here. A plain declaration checks
        // the rest of its cleanup in its own body.
        for item in template.synchronous_cleanup() {
            match item {
                bray_symbols::DependencyRequirement::SynchronousInputCleanup { subject, ty } => {
                    let future = crate::representation::type_representation(request, *ty)
                        == Some(bray_compiler_known::RepresentationRole::Future);

                    let parameter = match subject.subject_root() {
                        bray_symbols::DependencySubjectRoot::Parameter(ordinal) => usize::try_from(ordinal.raw())
                            .ok()
                            .and_then(|index| Some((index, parameters.get(index)?))),
                        _ => None,
                    };

                    let visible = future
                        && match parameter {
                            Some((index, parameter)) => {
                                let parts = match checked.entry(index) {
                                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                                    std::collections::btree_map::Entry::Vacant(entry) => {
                                        let parts = shapes
                                            .input_parts(parameter.ty())?
                                            .into_iter()
                                            .map(|(projections, _)| projections);

                                        entry.insert(parts.collect::<std::collections::BTreeSet<_>>())
                                    }
                                };

                                parts.contains(subject.projections())
                            }
                            None => false,
                        };

                    if !callee && !visible {
                        self.synchronous_cleanup.insert(item.clone().without_input());
                    }
                }
                _ if plain => {}
                item => {
                    self.synchronous_cleanup.insert(item.clone());
                }
            }
        }

        Ok(())
    }

    pub(super) fn record_cleanup_obligations(
        &mut self,
        operation: AnalysisOperationKind,
        execution: &ExecutionState,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
        input: Option<&bray_symbols::DependencyRequirement>,
        effects: Option<&[Effect]>,
    ) -> bool {
        let (ty, access) = match mutation {
            CleanupMutation::Opaque { ty, access, .. } => (*ty, *access),
            CleanupMutation::Lifecycle(call) => (call.ty, call.access),
            CleanupMutation::Unchanged | CleanupMutation::Recovery => return false,
        };

        let inherited_tail = matches!(operation, AnalysisOperationKind::ScopeExit { .. })
            && self
                .input
                .terminal_receiver
                .as_ref()
                .is_some_and(|receiver| self.storage.root_identity(access) == Some(receiver.root));

        let synchronous = self.synchronous_body();

        let values = self.request.semantic_values();
        let deferred = |ty| (!values.type_is_concrete(ty)).then_some(ty);

        if self.publish {
            if let CleanupMutation::Lifecycle(call) = mutation {
                let contract = &self.dependencies.lifecycle_dependencies()[&call.lifecycle.call.callable];

                // The receiver's own value supplies the lifecycle body's input cleanup.
                let receiver = operands
                    .receiver
                    .as_ref()
                    .filter(|target| target.is_exact())
                    .and_then(Target::value_observation_path)
                    .map(|path| self.execution.storage_path_value(execution, &path));

                for item in contract.synchronous_cleanup() {
                    if let bray_symbols::DependencyRequirement::SynchronousInputCleanup { subject, ty } = item {
                        let value = (subject.subject_root() == bray_symbols::DependencySubjectRoot::Receiver)
                            .then(|| receiver.clone())
                            .flatten();

                        match self.input_cleanup(execution, value, subject.projections(), *ty) {
                            Ok(cleanup) => self.synchronous_cleanup.extend(cleanup),
                            Err(error) => self.fail_query(error),
                        }
                    }
                }

                if call.lifecycle.call.callable.definition().callable_symbol().kind()
                    == bray_symbols::SymbolKind::Finalizer
                {
                    if !contract.synchronous_cleanup().is_empty() {
                        self.synchronous_cleanup
                            .insert(bray_symbols::DependencyRequirement::FinalizerBodyCleanup(call.ty));
                    }
                } else {
                    self.synchronous_cleanup.extend(
                        contract
                            .synchronous_cleanup()
                            .iter()
                            .filter(|item| {
                                !matches!(item, bray_symbols::DependencyRequirement::SynchronousInputCleanup { .. })
                            })
                            .cloned(),
                    );
                }
            }

            if inherited_tail {
                if !matches!(
                    operation,
                    AnalysisOperationKind::ScopeExit {
                        phase: AnalysisScopeExitPhase::TaskCancellationBroadcast,
                        ..
                    }
                ) {
                    self.receiver_cleanup.insert(ty);
                }
            } else if synchronous {
                if let Some(input) = input {
                    self.synchronous_cleanup.insert(input.clone());
                }

                // An unresolved task has compiler-known asynchronous finalization. A future
                // whose frame and supplying input are both unknown keeps its type obligation.
                if let CleanupMutation::Opaque { ty, .. } = mutation
                    && (crate::representation::type_representation(self.request, *ty)
                        == Some(bray_compiler_known::RepresentationRole::Task)
                        || input.is_none() && operands.inactive && operands.inactive_captures.is_none())
                {
                    self.synchronous_cleanup
                        .insert(bray_symbols::DependencyRequirement::SynchronousCleanup(*ty));
                }

                let received = match input {
                    Some(bray_symbols::DependencyRequirement::SynchronousInputCleanup { ty, .. }) => Some(*ty),
                    _ => None,
                };

                self.synchronous_cleanup
                    .extend(effects.into_iter().flatten().filter_map(|effect| {
                        let ty = match effect {
                            Effect::Mutation { kind, .. } | Effect::UnboundedMutation { kind, .. } => {
                                kind.cleanup_type()
                            }
                            Effect::CapturedCleanup { ty, .. } => Some(ty),
                            _ => None,
                        };

                        ty.filter(|&&ty| Some(ty) != received)
                            .and_then(|&ty| deferred(ty))
                            .map(bray_symbols::DependencyRequirement::SynchronousCleanup)
                    }));
            }
        }

        inherited_tail
    }

    pub(super) fn synchronous_body(&self) -> bool {
        !matches!(
            self.request.unit().root(),
            bray_bound_tree::BoundUnitRoot::CallableBody {
                execution: bray_symbols::CallableExecution::Asynchronous,
                ..
            } | bray_bound_tree::BoundUnitRoot::AnonymousCallable {
                execution: bray_symbols::CallableExecution::Asynchronous,
                ..
            }
        )
    }

    /// Resolves a synchronous input cleanup against the value that supplies the input.
    /// A future whose frame is known needs synchronous cleanup of its captures. The
    /// caller's own unchanged input forwards the requirement to its callers. Otherwise
    /// only the type is known. Inputs that cannot be futures keep their type obligation
    /// on the deferred callee edge.
    pub(super) fn input_cleanup(
        &self,
        execution: &ExecutionState,
        value: Option<crate::ExecutionCondition>,
        projections: &[bray_symbols::DependencyProjection],
        ty: bray_symbols::TypeId,
    ) -> crate::CheckerQueryResult<Vec<bray_symbols::DependencyRequirement>, C::UpstreamError> {
        use bray_symbols::DependencyRequirement;

        if !crate::dependency::call_checks_input(self.request, ty) {
            return Ok(Vec::new());
        }

        let values = self.request.semantic_values();

        let mut value = value;

        for (index, projection) in projections.iter().enumerate() {
            // A part that the value cannot select, such as any element of an array of generic
            // length, stays with the input that supplied the value. Otherwise its type is checked.
            let Some(component) =
                crate::storage::storage_projection(values, *projection).filter(|component| component.names_component())
            else {
                return Ok(match value.as_ref().and_then(|value| self.input_subject(value)) {
                    Some(subject) => vec![DependencyRequirement::SynchronousInputCleanup {
                        subject: bray_symbols::DependencySubject::new(
                            subject.subject_root(),
                            subject.projections().iter().chain(&projections[index..]).copied(),
                        ),
                        ty,
                    }],
                    None => vec![DependencyRequirement::SynchronousCleanup(ty)],
                });
            };

            // A value that holds another variant has no such payload to end.
            if let bray_symbols::DependencyProjection::UnionPayloadField { variant, .. } = *projection
                && let Some(active) = value.as_ref().and_then(crate::ExecutionCondition::known_variant)
                && active != variant
            {
                return Ok(Vec::new());
            }

            value = value.map(|value| value.project(component));
        }

        let future = crate::representation::type_representation(self.request, ty)
            == Some(bray_compiler_known::RepresentationRole::Future);

        if future
            && let Some(frame) = value
                .as_ref()
                .and_then(|value| value.deferred_value())
                .filter(|frame| !frame.unknown_possible(&execution.ordinary_proof()))
            && let Some(captures) = self.execution.inactive_frame_capture_types(execution, frame)
        {
            return Ok(captures.into_iter().map(DependencyRequirement::SynchronousCleanup).collect());
        }

        if let Some(subject) = value.as_ref().and_then(|value| self.input_subject(value)) {
            return Ok(vec![DependencyRequirement::SynchronousInputCleanup { subject, ty }]);
        }

        Ok(vec![DependencyRequirement::SynchronousCleanup(ty)])
    }

    /// The callable input that supplied this value at entry, when it is still that value.
    pub(super) fn input_subject(&self, value: &crate::ExecutionCondition) -> Option<bray_symbols::DependencySubject> {
        let mut value = value.without_captured_storage();
        let mut components = Vec::new();

        // Cleanup of an owner's other parts and observations keep a part's entry value.
        let place = loop {
            value = match value.kind() {
                crate::ExecutionConditionKind::Input(name) => break name.clone(),
                // An observation without an owner, such as one after a failed cleanup, keeps its contents.
                crate::ExecutionConditionKind::Observation { owner, contents, .. } => if owner.is_unknown() {
                    contents
                } else {
                    owner
                }
                .without_captured_storage(),
                crate::ExecutionConditionKind::DeferredValue { value, .. } => value.without_captured_storage(),
                crate::ExecutionConditionKind::PostState(
                    bray_bound_tree::StorageMutation::Cleanup(_)
                    | bray_bound_tree::StorageMutation::CleanupFailure { .. },
                    owner,
                ) => owner.without_captured_storage(),
                crate::ExecutionConditionKind::Projection(projection, owner) => {
                    components.push(*projection);

                    owner.without_captured_storage()
                }
                _ => return None,
            };
        };

        let root = crate::dependency::parameter_root(self.request, place.reference()?)?;

        let projections = place
            .projections
            .iter()
            .chain(components.iter().rev())
            .map(|projection| crate::storage::dependency_projection(self.request, *projection))
            .collect::<Option<Vec<_>>>()?;

        Some(bray_symbols::DependencySubject::new(root, projections))
    }

    /// A synchronous body ending a value its caller supplied cannot see that value's
    /// inactive frame. Each call checks the actual value instead: an open type, or a future
    /// whose frame this body did not create. The ended value must still be an input's entry
    /// value, such as an unchanged part of an input, or one that a callee returned or took out
    /// of a borrowed input. An open value counts only when its input is owned, since a
    /// borrowed input's target stays with the caller.
    pub(super) fn received_input(
        &self,
        execution: &ExecutionState,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
    ) -> Option<bray_symbols::DependencyRequirement> {
        let CleanupMutation::Opaque { ty, .. } = mutation else {
            return None;
        };

        if !self.synchronous_body() {
            return None;
        }

        let path = operands.task_path.as_deref()?;
        let open = !self.request.semantic_values().type_is_concrete(*ty);

        if !open && !(operands.inactive && operands.inactive_captures.is_none()) {
            return None;
        }

        let value = self.execution.storage_path_value(execution, path);

        // A part whose own value is no longer tracked, such as a nullable payload after its
        // presence test or an enum payload after its variant test, is still the matching part of an
        // owned root that holds its entry value. An observation of nothing is not tracked either.
        let untracked = value.is_unknown()
            || matches!(value.kind(),
            crate::ExecutionConditionKind::Observation { owner, contents, .. } if owner.is_unknown() && contents.is_unknown());

        let subject = if untracked && self.owned_input(path.root) {
            let entry = bray_bound_tree::StoragePath {
                root: path.root,
                projections: std::sync::Arc::new([]),
            };

            let root = self.input_subject(&self.execution.storage_path_value(execution, &entry))?;
            let projections = crate::storage::dependency_projections(self.request, &path.projections)?;

            bray_symbols::DependencySubject::new(
                root.subject_root(),
                root.projections().iter().copied().chain(projections),
            )
        } else {
            self.input_subject(&value)?
        };

        if open
            && !self.storage.identity_entries().any(|(identity, _)| {
                self.formal_root(identity) == Some(subject.subject_root()) && self.owned_input(identity)
            })
        {
            return None;
        }

        Some(bray_symbols::DependencyRequirement::SynchronousInputCleanup { subject, ty: *ty })
    }

    /// Whether the callable owns this input rather than borrowing it from its caller.
    fn owned_input(&self, identity: bray_bound_tree::StorageIdentityId) -> bool {
        self.storage.identity_type(identity).is_some_and(|input| {
            !matches!(
                self.request.semantic_values().type_data(input),
                bray_symbols::TypeData::Borrow { .. }
            )
        })
    }
}
