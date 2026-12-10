use std::borrow::Cow;
use std::collections::BTreeMap;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpressionId, StorageAccessPlan, StorageAccessPurpose, StorageAddressValue,
    StorageOutcomeRows, StorageValueBoundary,
};

use crate::CheckerRequestContext;

use crate::analysis::id::AnalysisOperationId;
use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind};
use crate::analysis::storage_flow::memory::{ReachedAccess, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

use super::collector::StorageFlowCollector;

pub(in crate::analysis::storage_flow::check::analysis) type OperationAccesses =
    BTreeMap<StorageAccessPlan, Option<ReachedAccess>>;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(in crate::analysis::storage_flow) fn apply_operation(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
        task: Option<crate::analysis::guarantee::TaskSelection>,
    ) {
        let kind = operation.kind();

        if let AnalysisOperationKind::ScopedResult(transfer) = kind {
            use crate::analysis::model::ScopedResultDestination;

            match transfer.destination {
                ScopedResultDestination::Region { .. } => state.result_dependencies.select_scoped_region(transfer),
                ScopedResultDestination::Incident { pending } => {
                    self.retain_scoped_result_incident(state, transfer, pending);
                }
                ScopedResultDestination::Discard => {
                    state.result_dependencies.take_value(transfer.invocation);
                }
                ScopedResultDestination::Capability(_) => {}
            }

            self.transfer_scoped_storage(state, transfer);
            self.publish_capture_retirements(state, (operation.id(), None), StorageValueBoundary::Execution);

            if self.publish && transfer.source.is_some() {
                self.completions.record(
                    self.block(),
                    bray_bound_tree::StorageMutation::ScopedResult {
                        occurrence: transfer.invocation,
                        variant: transfer.selected_variant(),
                    },
                    Default::default(),
                );
            }

            return;
        }

        match kind {
            AnalysisOperationKind::Result {
                expression,
                phase:
                    crate::analysis::model::AnalysisResultPhase::Begin
                    | crate::analysis::model::AnalysisResultPhase::Production,
                ..
            } => {
                self.initialize_operation_storage(state, kind);
                self.acquire_generator_storage(state, expression);

                self.publish_capture_retirements(state, (operation.id(), None), StorageValueBoundary::Execution);

                self.execution.transfer_operation(
                    state.execution.as_mut().expect("reachable storage state has execution facts"),
                    kind,
                    None,
                    None,
                    &[],
                );

                return;
            }
            AnalysisOperationKind::Suspension {
                occurrence,
                kind: crate::analysis::model::AnalysisSuspensionKind::ScopedCall,
            } => {
                // Entry already transferred these inputs. Record live storage
                // without evaluating or transferring them again.
                if self.publish {
                    let dependencies = self.dependencies;

                    let contract = dependencies.deferred_expression(occurrence).map(|id| {
                        dependencies
                            .contract(id)
                            .expect("scoped suspension retains its checked contract")
                    });

                    let mut unavailable = Vec::new();

                    if let Some(contract) = contract {
                        super::super::dependencies::collect_unsatisfied_dependencies(
                            self.request.semantic_values(),
                            self.storage,
                            self.refinements.active_refinements(&state.refinements),
                            state,
                            contract,
                            &mut unavailable,
                        );
                    }

                    self.record_suspension(
                        state,
                        occurrence,
                        contract.into_iter().flat_map(|contract| contract.required_subjects()),
                        unavailable,
                    );
                }

                return;
            }
            _ => {}
        }

        if let AnalysisOperationKind::Suspension { occurrence, .. } = kind {
            let (retained, unavailable) = self.awaited_dependencies(state, kind);

            self.record_suspension(state, occurrence, retained, unavailable);
        }

        if let Some(occurrence) = operation.cleanup_suspension() {
            self.record_suspension(state, occurrence, [], []);
        }

        let task = task.or_else(|| {
            self.execution.task_observation_outcome(
                state.execution.as_ref().expect("reachable storage state has execution facts"),
                kind,
            )
        });

        let task_outcome = task.as_ref().map(|selection| selection.outcome);

        let panic_report = task
            .as_ref()
            .and_then(|selection| self.apply_task_observation(state, operation, selection));

        let refinements = std::mem::take(&mut state.refinements);
        let universe = self.refinements;

        self.observe_absence(state, universe.active_refinements(&refinements));

        let mut execution = state.execution.take().expect("reachable storage state has execution facts");

        if let AnalysisOperationKind::Bound(AnyBoundNodeId::Expression(expression)) = kind
            && let Some(generator) = self.execution.yield_targets.get(&expression).copied()
        {
            self.append_generator_element(state, expression, generator);
        }

        // A call's reports keep only the dependencies that its reachable failure rows can carry.
        if let AnalysisOperationKind::Call { invocation, phase: AnalysisCallPhase::Attempt } = kind {
            self.execution.prepare_failure_rows(&mut execution, invocation);
        }

        self.retain_operation_reports(state, *operation, &execution, task_outcome);

        self.transfer_result_dependencies(state, kind, &execution, task_outcome, panic_report.as_deref());

        let accesses = self.capture_transfer_accesses(state, &execution, kind);

        if self.publish
            && !matches!(
                kind,
                AnalysisOperationKind::Result { .. }
                    | AnalysisOperationKind::Call { phase: AnalysisCallPhase::Input, .. }
            )
        {
            self.trusted.before_operation(self.execution, &execution, kind, &|plan| {
                accesses
                    .get(&plan)?
                    .as_ref()?
                    .address
                    .single_location()?
                    .value_observation_path()
            });
        }

        let first_continuation = self.cleanup_continuations.len();

        let displaced = self.apply_cleanup(state, &mut execution, operation);

        for continued in &mut self.cleanup_continuations[first_continuation..] {
            continued.refinements = refinements.clone();
        }

        if !state.reachable {
            return;
        }

        self.apply_operation_effects(state, operation, execution, refinements, task.as_ref(), accesses);

        state.release_displaced_loans(displaced, self.storage, self.input);
    }

    pub(in crate::analysis::storage_flow) fn resume_cleanup(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
    ) {
        let mut execution = state
            .execution
            .take()
            .expect("a cleanup continuation owns its reached execution state");

        let first_continuation = self.cleanup_continuations.len();
        let accesses = self.capture_transfer_accesses(state, &execution, operation.kind());

        let displaced = self.apply_cleanup(state, &mut execution, operation);

        if state.reachable {
            let refinements = std::mem::take(&mut state.refinements);

            self.apply_operation_effects(state, operation, execution, refinements, None, accesses);
            state.release_displaced_loans(displaced, self.storage, self.input);
        }

        // A sibling captures the refinements already known when its action ran.
        debug_assert!(
            self.cleanup_continuations[first_continuation..]
                .iter()
                .all(|continued| continued.execution.is_some())
        );
    }

    pub(in crate::analysis::storage_flow) fn merge_completed(
        &self,
        state: &mut StorageFlowState,
        incoming: &StorageFlowState,
        expression: BoundExpressionId,
    ) {
        let root = crate::ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression));

        let (published, left, right) = self.execution.completion_sources(
            [state, incoming].map(|state| {
                state
                    .execution
                    .as_ref()
                    .expect("a completed alternative retains execution facts")
            }),
            expression,
        );

        // The join names the path of each alternative, so the effects of each keep their own condition.
        state.merge(
            incoming,
            crate::analysis::guarantee::ExecutionJoin::Result {
                expression,
                sources: [&left, &right],
                root: &root,
                published: published.as_ref(),
            },
        );

        let execution = state.execution.as_mut().expect("normal completion retains execution facts");

        self.execution.publish_completion(execution, expression);
    }

    fn apply_operation_effects(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
        execution: crate::analysis::guarantee::ExecutionState,
        refinements: crate::analysis::refinement::RefinementSet,
        task: Option<&crate::analysis::guarantee::TaskSelection>,
        mut reached_accesses: OperationAccesses,
    ) {
        let kind = operation.kind();
        let occurrence = kind.occurrence();
        let mut execution = execution;

        let completing = matches!(
            kind,
            AnalysisOperationKind::Call {
                phase: AnalysisCallPhase::Input | AnalysisCallPhase::Completion,
                ..
            } | AnalysisOperationKind::Result { .. }
        );

        let (assignment_plan, destination) = self.operation_assignment(state, kind, completing);

        let assignment = destination.as_ref().map(|access| &access.address);

        let single_phase = self.execution.single_phase_invocation(kind);

        let captures = self.capture_operation_inputs(state, operation, &execution, &refinements, &mut reached_accesses);

        let captures = captures.as_deref().unwrap_or_default();

        let (attempt, intrinsic) =
            self.prepare_call_admission(state, &mut execution, kind, completing, (single_phase, captures));

        let assignment_mutation = assignment_plan.map(|plan| self.assignment_mutation(kind, plan, &execution));

        if kind.awaited_expression().is_none() {
            self.prepare_frame_execution(&state.memory, &mut execution, operation, &[]);
        }

        let invocation_roots =
            attempt.map(|_| self.invocation_state_roots(state, occurrence, execution.admitted_call(occurrence)));

        self.start_frame_effects(state, &mut execution, kind);

        let bind_values = single_phase.is_some()
            || matches!(kind, AnalysisOperationKind::Call { phase: AnalysisCallPhase::Attempt, .. });

        let local_effects = if let Some(mutation) = assignment_mutation {
            super::super::transfers::location_effects(assignment, mutation, None).collect()
        } else if !completing && invocation_roots.is_none() && !intrinsic {
            self.value_transfer_effects(kind, &reached_accesses)
        } else {
            Vec::new()
        };

        let local_effects = local_effects.as_slice();
        let assignment_effects = assignment_mutation.map(|_| local_effects);

        if bind_values
            && !intrinsic
            && execution
                .admitted_call(occurrence)
                .is_none_or(|entry| entry.outputs.0.is_empty())
        {
            self.begin_value_transition(&state.memory, &mut execution, operation, &[]);
        }

        let started = kind
            .explicit_attempt_expression()
            .and_then(|expression| self.execution.started_future(&execution, expression));

        let mut failure_prefixes = super::super::effect_rows::EffectRows::new();
        let mut returned_referents = BTreeMap::new();

        let assignment_roots =
            assignment_plan.map(|plan| self.prepare_assignment(state, kind, plan.access(), assignment));

        let outcomes = self.begin_transition(
            state,
            operation,
            &execution,
            invocation_roots.as_deref(),
            started.as_ref(),
            (&mut failure_prefixes, &mut returned_referents),
        );

        if bind_values && intrinsic {
            self.begin_value_transition(
                &state.memory,
                &mut execution,
                operation,
                outcomes.as_ref().map_or(&[], bray_symbols::DependencyEffectOutcomes::possible),
            );
        }

        if self.publish {
            self.trusted
                .capture_returned_witness_transfers(self.execution, &execution, kind);
        }

        let call_effects = outcomes.as_ref().map(bray_symbols::DependencyEffectOutcomes::normal);

        let possible_effects = outcomes.as_ref().map(bray_symbols::DependencyEffectOutcomes::possible);

        if let Some(effects) = possible_effects {
            state.memory.observe_effect_types(effects, Some(occurrence));
        }

        let (escaped, escape_prefix) = self.operation_escapes(
            state,
            &execution,
            kind,
            (assignment_roots.as_ref(), assignment_effects),
            (invocation_roots.as_ref(), call_effects),
            started.is_some(),
        );

        if !completing {
            self.check_terminal_operation(
                state,
                kind,
                assignment_effects,
                assignment_mutation,
                possible_effects,
                invocation_roots.as_deref().unwrap_or(&[]),
                &escaped.reached,
            );
        }

        let guarded = self
            .publish
            .then(|| self.execution.operation_outcome_rows(&execution, kind, task))
            .flatten();

        let transition = (operation.id(), guarded.as_ref());

        let invalidation = (!completing)
            .then(|| {
                self.prepare_operation_invalidation(
                    state,
                    &mut execution,
                    (operation, guarded.as_ref()),
                    (local_effects, call_effects, returned_referents),
                    invocation_roots.as_deref(),
                    &escaped.published,
                    intrinsic,
                )
            })
            .flatten();

        let unique_assignment = assignment.and_then(StorageAddressValue::single_location).cloned();

        let assignment_target = self.typed_assignment_target(unique_assignment.as_ref(), assignment_plan);

        if let Some(plan) = assignment_plan {
            reached_accesses.insert(plan, destination);
        }

        let mut admitted = false;

        if !completing {
            let can_fail = attempt.is_some()
                && self.capture_failure_effects(
                    state,
                    kind,
                    &execution,
                    outcomes.as_ref(),
                    &failure_prefixes,
                    invocation_roots
                        .as_ref()
                        .expect("a call attempt retains its reached input regions"),
                );

            state.execution = Some(execution);

            let call = self.admit_operation_inputs(
                state,
                operation,
                transition,
                &refinements,
                can_fail,
                &mut reached_accesses,
            );

            execution = state.execution.take().expect("admission retains execution facts");
            admitted = kind.awaited_expression().is_some() || call.is_some();

            if !escape_prefix.is_empty() {
                state.effect_prefix.include(&escape_prefix);
            }

            let performed = if started.is_some() {
                // The owning task publishes the actual body prefix when observed.
                Some(&[crate::analysis::storage_flow::memory::Effect::Ambient][..])
            } else {
                call_effects
            };

            self.record_operation_effects(state, kind, performed, local_effects);

            if let Some((target, ty)) = assignment_target
                && assignment_mutation.is_some()
            {
                self.record_current_write(state, target, ty);
            }

            let assignment = assignment_target.filter(|(target, _)| target.is_exact());

            self.transfer_operation_execution(&mut execution, kind, call, invalidation.as_ref(), assignment, captures);
        }

        self.transfer_result_or_input_execution(&mut execution, kind, captures);

        state.execution = Some(execution);

        state.memory.escape_regions(escaped.published, Some(occurrence));

        state.memory.escape_borrowed_regions(escaped.borrowed, Some(occurrence));

        self.apply_call_effects(state, kind, call_effects, invalidation.as_ref());

        if completing {
            self.end_assignment_operator_inputs(state, kind);
        }

        self.finish_storage_operation(
            state,
            operation,
            refinements,
            (invalidation.as_ref(), guarded.as_ref()),
            admitted,
            &mut reached_accesses,
        );

        if !completing {
            self.record_operation_observations(operation, guarded, unique_assignment, invalidation);
        }
    }

    /// The assignment destination that a non-completing operation plans, with the access it reaches.
    fn operation_assignment(
        &self,
        state: &StorageFlowState,
        kind: AnalysisOperationKind,
        completing: bool,
    ) -> (Option<StorageAccessPlan>, Option<ReachedAccess>) {
        let plan = (!completing)
            .then(|| {
                kind.storage_plans(self.storage)
                    .find(|plan| plan.purpose() == StorageAccessPurpose::Assignment)
            })
            .flatten();

        let destination = plan.and_then(|plan| {
            let expression = plan.occurrence().expression().expect("assignment retains its expression");

            self.assignment_destination(&state.memory, expression, plan.access())
                .map(Cow::into_owned)
        });

        (plan, destination)
    }

    /// Admits a single-phase invocation inline with its captures, and records the admission checks of
    /// a call attempt or a single-phase invocation. Returns the attempted call and whether the
    /// operation is an intrinsic memory operation.
    fn prepare_call_admission(
        &mut self,
        state: &StorageFlowState,
        execution: &mut crate::analysis::guarantee::ExecutionState,
        kind: AnalysisOperationKind,
        completing: bool,
        (single_phase, captures): (Option<BoundExpressionId>, &[bray_bound_tree::StorageValueCapture]),
    ) -> (Option<bray_bound_tree::BoundExecutionSite>, bool) {
        if let Some(expression) = single_phase {
            self.execution.admit_inline_invocation(execution, expression, captures);
        }

        let attempt = (!completing).then(|| self.call_attempt(kind)).flatten();

        let memory_operation = kind
            .explicit_attempt_expression()
            .and_then(|expression| self.memory.operation(expression));

        let intrinsic = memory_operation.is_some();

        self.call_admission = if (attempt.is_some() || single_phase.is_some()) && (self.publish || intrinsic) {
            let protected_initialized = memory_operation
                .is_some_and(|operation| self.protected_input_initialized(&state.memory, execution, operation));

            self.execution
                .call_admission_checks(execution, kind.occurrence(), protected_initialized)
        } else {
            None
        };

        // A body evaluated at compile time establishes even asserted requirements as ordinary
        // ones. Once the caller proves them, lowering must not check them at runtime.
        if self.publish
            && self
                .call_admission
                .as_ref()
                .is_some_and(crate::analysis::guarantee::CallAdmissionChecks::needs_no_runtime_check)
        {
            self.preconditions.entry(kind.occurrence()).or_insert(true);
        }

        (attempt, intrinsic)
    }

    /// Admits the inputs of an awaited suspension, or of a call attempt that transfers them, with
    /// the execution facts that the state holds. Returns the inputs of an admitted call.
    fn admit_operation_inputs(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
        transition: (AnalysisOperationId, Option<&StorageOutcomeRows>),
        refinements: &crate::analysis::refinement::RefinementSet,
        can_fail: bool,
        accesses: &mut OperationAccesses,
    ) -> Option<(Option<crate::ExecutionCondition>, bool)> {
        let kind = operation.kind();

        if let Some(expression) = kind.awaited_expression() {
            let execution = state.execution.as_mut().expect("admitted await retains execution facts");

            self.execution.admit_await_inputs(execution, expression);
            self.finish_admission(state, kind, transition, refinements, can_fail);

            return None;
        }

        // An intrinsic memory operation admits its inputs only when it commits buffer cleanup.
        let transfers_inputs = kind
            .explicit_attempt_expression()
            .and_then(|expression| self.memory.operation(expression))
            .is_none_or(|operation| crate::memory::execution::commits_buffer_cleanup(operation.kind()));

        (matches!(kind, AnalysisOperationKind::Call { phase: AnalysisCallPhase::Attempt, .. }) && transfers_inputs)
            .then(|| self.admit_call_attempt(state, operation, transition, refinements, can_fail, accesses))
    }

    fn transfer_operation_execution(
        &self,
        execution: &mut crate::analysis::guarantee::ExecutionState,
        operation: AnalysisOperationKind,
        admitted: Option<(Option<crate::ExecutionCondition>, bool)>,
        invalidation: Option<&bray_bound_tree::StorageInvalidation>,
        assignment: Option<(&Target, bray_symbols::TypeId)>,
        captures: &[bray_bound_tree::StorageValueCapture],
    ) {
        if let Some(admitted) = admitted {
            self.execution
                .produce_call_attempt(execution, operation.occurrence(), admitted, invalidation, assignment);
        } else {
            self.execution
                .transfer_operation(execution, operation, invalidation, assignment, captures);
        }
    }

    /// Transfers the execution facts of a result or call input operation, which admits no inputs,
    /// and records the entry check that a call input proves.
    fn transfer_result_or_input_execution(
        &mut self,
        execution: &mut crate::analysis::guarantee::ExecutionState,
        kind: AnalysisOperationKind,
        captures: &[bray_bound_tree::StorageValueCapture],
    ) {
        if !matches!(
            kind,
            AnalysisOperationKind::Result { .. } | AnalysisOperationKind::Call { phase: AnalysisCallPhase::Input, .. }
        ) {
            return;
        }

        self.execution.transfer_operation(execution, kind, None, None, captures);

        if let AnalysisOperationKind::Call { invocation, phase: AnalysisCallPhase::Input } = kind
            && let Some(proven) = self.execution.capture_entry_check(execution, invocation)
            && self.publish
        {
            self.preconditions
                .entry(invocation)
                .and_modify(|previous| *previous &= proven)
                .or_insert(proven);
        }
    }

    fn transfer_result_dependencies(
        &mut self,
        state: &mut StorageFlowState,
        kind: AnalysisOperationKind,
        execution: &crate::analysis::guarantee::ExecutionState,
        task_outcome: Option<bray_bound_tree::StorageTaskOutcome>,
        panic_report: Option<&bray_bound_tree::ReportDependencies>,
    ) {
        let completed = match kind {
            AnalysisOperationKind::Call {
                invocation: bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)),
                phase: AnalysisCallPhase::Completion,
            } => self.execution.awaited_value_dependencies(execution, expression, task_outcome),
            _ => None,
        };

        let combined = panic_report.map(|report| {
            report
                .requirements
                .items()
                .chain(completed.iter().flat_map(|completed| completed.iter()))
                .cloned()
                .collect()
        });

        let awaited = combined.as_ref().or(completed.as_deref());

        let mut transfer = crate::dependency::ResultTransfer::new(
            self.request,
            self.execution.semantics.types(),
            self.execution.semantics.selections(),
            self.patterns,
            self.values,
            self.storage,
            &mut state.result_dependencies,
        );

        if let Err(error) = transfer.operation(
            kind,
            kind.occurrence()
                .expression()
                .and_then(|id| self.execution.yield_targets.get(&id).copied()),
            awaited,
        ) {
            self.fail_query(error);
        }
    }
}
