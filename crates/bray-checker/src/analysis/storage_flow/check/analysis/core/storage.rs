use crate::analysis::model::AnalysisResultPhase;

use std::borrow::Cow;
use std::collections::BTreeMap;

use bray_bound_tree::{
    AnyBoundNodeId, BorrowCapabilityId, MemoryOperationStatus, Refinement, StorageAccessPlan, StorageAccessPurpose,
    StorageExitPoint, StorageOperationStatus, StorageOutcomeRows, StorageProjection, StorageStateTarget,
};

use crate::{CheckerQueryError, CheckerRequestContext};

use crate::analysis::id::AnalysisOperationId;
use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind, AnalysisScopeExitPhase};
use crate::analysis::storage_flow::decision::{diagnostic_kind, more_conservative};
use crate::analysis::storage_flow::memory::{ReachedAccess, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

use super::collector::StorageFlowCollector;
use super::operation::OperationAccesses;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn observe_absence<'refinements>(
        &self,
        state: &mut StorageFlowState,
        refinements: impl Iterator<Item = &'refinements Refinement> + Clone,
    ) {
        for refinement in refinements.clone() {
            if let bray_bound_tree::RefinementKind::Pattern {
                access,
                predicate: bray_bound_tree::PatternPredicate::ActiveUnionVariant(active),
                value,
                ..
            } = refinement.kind()
                && let Some(payloads) = self
                    .storage
                    .logical_path(access)
                    .and_then(|path| self.input.variant_payloads.get(path))
            {
                for payload in payloads {
                    if let Some(StorageProjection::ActiveUnionPayloadField { variant, .. }) = payload.projections.last()
                        && (*variant == active) != value
                    {
                        // The absent variant is an ownership fact even when its payload has no source binding.
                        state.initialization.mark_no_payload(payload.clone());
                    }
                }
            }

            let access = match refinement.kind() {
                bray_bound_tree::RefinementKind::Pattern {
                    access,
                    predicate: bray_bound_tree::PatternPredicate::NullableAbsent,
                    value: true,
                    ..
                }
                | bray_bound_tree::RefinementKind::Pattern {
                    access,
                    predicate: bray_bound_tree::PatternPredicate::NullablePresent,
                    value: false,
                    ..
                } => Some(access),
                bray_bound_tree::RefinementKind::NullablePresence { expression, is_present: false } => self
                    .storage
                    .node_plans(expression.into())
                    .find(|plan| plan.purpose() == StorageAccessPurpose::Read)
                    .map(|plan| plan.access()),
                _ => None,
            };

            if let Some(payload) = access
                .and_then(|access| self.storage.projected_access(access, &[StorageProjection::NullableValue]))
                .and_then(|payload| self.storage.logical_path(payload))
            {
                state.initialization.mark_no_payload(payload.clone());
            }
        }
    }

    pub(super) fn apply_storage_operation<'refinements>(
        &mut self,
        state: &mut StorageFlowState,
        operation: &AnalysisOperation,
        refinements: impl Iterator<Item = &'refinements Refinement> + Clone,
        (invalidation, rows): (Option<&bray_bound_tree::StorageInvalidation>, Option<&StorageOutcomeRows>),
        admitted: bool,
        (accesses, produced): (&mut OperationAccesses, &mut BTreeMap<StorageAccessPlan, Target>),
    ) -> Option<(MemoryOperationStatus, Option<Target>)> {
        if let AnalysisOperationKind::ScopeExit { scope, exit, phase, .. } = operation.kind() {
            state.memory.finish_value_transfers();

            if phase == AnalysisScopeExitPhase::LifecycleResolution {
                self.report_escaping_storage_dependencies(state, scope, exit);

                if self.publish {
                    self.exits.record_lifecycle(StorageExitPoint::new(scope, exit), state);
                }

                self.end_scope(state, scope, exit);
            }

            return None;
        }

        if matches!(
            operation.kind(),
            AnalysisOperationKind::Call { phase: AnalysisCallPhase::Input, .. }
        ) {
            return None;
        }

        if let AnalysisOperationKind::PatternObservation(pattern) = operation.kind() {
            state
                .observed_pattern_bindings
                .extend(self.input.definitions(AnyBoundNodeId::from(pattern).into()));

            return None;
        }

        if matches!(operation.kind(), AnalysisOperationKind::Recovery(_)) {
            state.recovered = true;
            self.is_recovered = true;
        }

        if let Some(invalidation) = invalidation {
            state.invalidate_observed_absence(invalidation, &self.input.footprint.discriminants);
        }

        if let AnalysisOperationKind::Call { invocation, phase } = operation.kind() {
            match invocation {
                bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(_))
                    if phase == AnalysisCallPhase::Attempt =>
                {
                    if !admitted {
                        self.apply_operation_inputs(state, (operation, rows), refinements, invalidation, accesses);
                    }

                    state.memory.finish_value_transfers();

                    return None;
                }
                bray_bound_tree::BoundExecutionSite::CallInput { .. }
                | bray_bound_tree::BoundExecutionSite::Iterate(_)
                | bray_bound_tree::BoundExecutionSite::Next(_)
                | bray_bound_tree::BoundExecutionSite::ScopedEnter(_)
                | bray_bound_tree::BoundExecutionSite::ScopedExit(_) => {
                    if phase == AnalysisCallPhase::Attempt {
                        if !admitted {
                            self.apply_operation_inputs(state, (operation, rows), refinements, invalidation, accesses);
                        }
                    } else {
                        if let Some(result) = self.invocation_result(invocation) {
                            state.initialization.initialize(&result);
                        }

                        state.memory.complete_transition(invocation);
                    }

                    state.memory.finish_value_transfers();

                    return None;
                }
                bray_bound_tree::BoundExecutionSite::Node(_) => {}
                bray_bound_tree::BoundExecutionSite::Cleanup(_) => {
                    panic!("cleanup suspension is not a call phase")
                }
            }
        }

        let expression = operation.kind().occurrence().expression();

        let awaited = expression.filter(|expression| {
            matches!(
                self.request.view().expression(*expression),
                Some(bray_bound_tree::BoundExpression::Await(_))
            )
        });

        if awaited.is_some() && matches!(operation.kind(), AnalysisOperationKind::Suspension { .. }) {
            return None;
        }

        self.initialize_operation_storage(state, operation.kind());

        let storage = self.storage;

        for plan in operation
            .kind()
            .storage_plans(storage)
            .filter(|plan| !storage.access_is_produced_at(plan.access(), operation.kind().occurrence()))
        {
            let _ = self.apply_plan(
                state,
                (operation.id(), rows),
                plan,
                refinements.clone(),
                invalidation,
                accesses.remove(&plan),
            );
        }

        let memory = if matches!(operation.kind(), AnalysisOperationKind::Result { .. }) {
            None
        } else {
            self.apply_memory_operation(state, operation, rows, refinements.clone())
        };

        if memory
            .as_ref()
            .is_none_or(|(status, _)| *status == MemoryOperationStatus::Valid)
        {
            if memory.is_some() {
                let occurrence = operation.kind().occurrence();

                if let Some(result) = self.invocation_result(occurrence)
                    && state.memory.has_stored_value(&result)
                {
                    let result = crate::analysis::storage_flow::memory::Target::storage(result);

                    // Intrinsics produce current values. Admit that result into the
                    // same pending transfer used by ordinary call completion.
                    state.memory.stage_value(occurrence, &result, result.clone());
                }

                // A completed reference has an identity even when its origin is opaque.
                self.prepare_intrinsic_result_references(state, occurrence);
            }

            state.memory.complete_transition(operation.kind().occurrence());

            self.transfer_memory_result_state(state, operation.kind().node());

            // Result accesses can reach storage through a newly returned borrow.
            // Resolve and validate them only after that borrow has been published.
            for plan in operation
                .kind()
                .storage_plans(storage)
                .filter(|plan| storage.access_is_produced_at(plan.access(), operation.kind().occurrence()))
            {
                let reached =
                    self.apply_plan(state, (operation.id(), rows), plan, refinements.clone(), invalidation, None);

                if plan.purpose().transfers_value()
                    && let Some(target) = reached
                {
                    produced.insert(plan, target);
                }
            }
        }

        state.memory.finish_value_transfers();

        if let crate::CheckerUnitRoot::Expression(root) = self.request.root()
            && operation.kind().node() == root.into()
            && matches!(self.request.semantic_context(), crate::SemanticUnitContext::RuntimeDefault(_))
        {
            self.report_escaping_default_storage(state, root);
        }

        memory
    }

    pub(super) fn apply_operation_inputs<'refinements>(
        &mut self,
        state: &mut StorageFlowState,
        (operation, rows): (&AnalysisOperation, Option<&StorageOutcomeRows>),
        refinements: impl Iterator<Item = &'refinements Refinement> + Clone,
        invalidation: Option<&bray_bound_tree::StorageInvalidation>,
        accesses: &mut OperationAccesses,
    ) {
        for plan in operation.kind().storage_plans(self.storage) {
            let _ = self.apply_plan(
                state,
                (operation.id(), rows),
                plan,
                refinements.clone(),
                invalidation,
                accesses.remove(&plan),
            );
        }
    }

    pub(super) fn apply_plan<'refinements>(
        &mut self,
        state: &mut StorageFlowState,
        operation: (AnalysisOperationId, Option<&StorageOutcomeRows>),
        plan: StorageAccessPlan,
        refinements: impl Iterator<Item = &'refinements Refinement> + Clone,
        invalidation: Option<&bray_bound_tree::StorageInvalidation>,
        reached: Option<Option<ReachedAccess>>,
    ) -> Option<Target> {
        let purpose = self.storage.effective_purpose(plan);
        let access = self.operation_access(plan, purpose);

        let mut targets = reached.unwrap_or_else(|| {
            if matches!(purpose, StorageAccessPurpose::Assignment | StorageAccessPurpose::Write)
                && let Some(expression) = plan.occurrence().expression()
            {
                self.assignment_destination(&state.memory, expression, access)
                    .map(Cow::into_owned)
            } else {
                let execution = state
                    .execution
                    .as_ref()
                    .expect("a reached storage access retains its evaluated operands");

                self.evaluated_access(&state.memory, execution, access)
            }
        });

        let borrow = self.storage.borrow_for_plan(plan);

        let formed = if matches!(purpose, StorageAccessPurpose::Borrow(_)) {
            borrow.and_then(|loan| self.prepare_formed_borrow(state, plan, loan, &mut targets))
        } else {
            None
        };

        let outcome = self.operation_status(state, plan, purpose, refinements.clone(), targets.as_ref());

        let mut status = outcome.status;

        if matches!(
            status,
            StorageOperationStatus::Uninitialized
                | StorageOperationStatus::InactiveUnionPayload
                | StorageOperationStatus::InactiveProjection
                | StorageOperationStatus::NotCopyable
        ) {
            if state.recovered {
                // Recovery has cleared these guarantees. Other established storage
                // facts still participate in borrow and authority checking.
                status = StorageOperationStatus::Recovered;
            } else if status != StorageOperationStatus::InactiveUnionPayload {
                panic!(
                    "Storage-flow analysis produced a state forbidden for one exact planned source operation. in apply_plan, unit: {:?}, origin: {:?}, expression: {:?}, access: {:?}, purpose: {:?}, status: {:?}, root: {:?}, initialized: {:?}, root id: {:?}, projections: {:?}, borrow chain: {:?}, active borrows: {:?}, refinements: {:?}",
                    self.request.unit().key(),
                    self.request
                        .view()
                        .expression(plan.expression())
                        .map(|expression| expression.origin()),
                    plan.expression(),
                    plan.access(),
                    purpose,
                    status,
                    self.storage
                        .root_identity(plan.access())
                        .and_then(|identity| self.storage.identity(identity)),
                    state.initialization,
                    self.storage.root_identity(plan.access()),
                    self.storage.resolved_projections(plan.access()),
                    self.borrow_chain(plan.access()).map(|chain| chain
                        .into_iter()
                        .map(|id| (id, self.storage.borrow_capability(id)))
                        .collect::<Vec<_>>()),
                    state.definitely_active_borrows,
                    refinements.collect::<Vec<_>>()
                );
            }
        }

        let target = if self.publish {
            let target = targets
                .as_ref()
                .filter(|_| status == StorageOperationStatus::Valid)
                .and_then(|targets| targets.address.single_location());

            // Diagnostics and the transition publication share the same resolved path.
            self.record_state_target(operation, StorageStateTarget::Access(plan), target.cloned());

            target
                .filter(|_| {
                    plan.purpose().transfers_value()
                        && self.storage.access_is_produced_at(plan.access(), plan.occurrence())
                })
                .cloned()
        } else {
            None
        };

        if status == StorageOperationStatus::Valid {
            if let Err(error) =
                self.apply_valid_operation(state, plan, purpose, (borrow, formed), targets, invalidation)
            {
                self.fail_query(error);

                return None;
            }
        } else if matches!(status, StorageOperationStatus::Recovered) {
            self.is_recovered = true;
        }

        if !self.publish {
            return None;
        }

        self.statuses
            .entry(plan)
            .and_modify(|current| *current = more_conservative(*current, status))
            .or_insert(status);

        if let Some(kind) = diagnostic_kind(status) {
            self.add_diagnostic(kind, plan, purpose, outcome.origin);
        }

        target
    }

    fn apply_valid_operation(
        &self,
        state: &mut StorageFlowState,
        plan: StorageAccessPlan,
        purpose: StorageAccessPurpose,
        (borrow, formed): (Option<BorrowCapabilityId>, Option<bray_symbols::TypeId>),
        targets: Option<ReachedAccess>,
        invalidation: Option<&bray_bound_tree::StorageInvalidation>,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        match purpose {
            StorageAccessPurpose::Move | StorageAccessPurpose::Initialize | StorageAccessPurpose::Assignment => {
                let reached = targets.as_ref().and_then(|access| access.address.single_location());

                let observed = reached
                    .and_then(|target| target.value_observation_path().or_else(|| target.storage_path().cloned()));

                let logical = observed.as_ref().or_else(|| {
                    (purpose == StorageAccessPurpose::Move)
                        .then(|| self.storage.logical_path(plan.access()))
                        .flatten()
                });

                let ty = self
                    .storage
                    .access(plan.access())
                    .expect("checked storage transition has its access")
                    .reached_type();

                if let Some(place) = logical {
                    if purpose == StorageAccessPurpose::Move {
                        // Ownership tracking retains the selected path independently of the memory transition.
                        state.initialization.record_move(place.clone(), plan.expression(), ty, true);
                    } else {
                        state.initialization.initialize(place);
                    }
                }

                if purpose == StorageAccessPurpose::Move
                    && let Some(execution) = state.execution.as_mut()
                {
                    self.execution.observe_storage_move(execution, plan, reached);
                }

                if let Some(ReachedAccess { address: targets, .. }) = targets {
                    if purpose == StorageAccessPurpose::Move {
                        let admitted_input = self.storage.access_plan_role(plan)
                            == bray_bound_tree::StorageAccessPlanRole::PrivateInputAdmission;

                        // Admission transfers the private input to this invocation. Its
                        // protected payload remains initialized until the callee uses it.
                        if !admitted_input {
                            state.memory.consume_locations(&targets, ty);
                        }
                    } else {
                        state.memory.write_locations(&targets, ty, plan.expression(), invalidation);
                    }
                } else {
                    // A lifetime anchor cannot stand in for an unresolved physical target.
                    state.memory.invalidate(
                        &bray_bound_tree::StorageInvalidation::unknown(),
                        if purpose == StorageAccessPurpose::Move {
                            bray_symbols::DependencyMutationKind::Consume
                        } else {
                            bray_symbols::DependencyMutationKind::Write
                        },
                    );
                }
            }
            StorageAccessPurpose::Borrow(_) => {
                if let Some(borrow) = borrow {
                    state.active_borrows.insert(borrow);
                    state.definitely_active_borrows.insert(borrow);

                    if let (Some(ty), Some(reached)) = (formed, targets) {
                        let mut ancestors = crate::analysis::storage_flow::memory::borrow_chain_from(
                            self.storage,
                            Some(&state.memory),
                            reached.loan,
                        )
                        .expect("a successfully checked loan retains its authorizing ancestry");

                        ancestors.retain(|ancestor| *ancestor != borrow);

                        state.memory.borrow_reached_storage(
                            self.request.semantic_values(),
                            borrow,
                            reached.address,
                            ty,
                            ancestors.into(),
                        );
                    }
                }
            }
            StorageAccessPurpose::Read
            | StorageAccessPurpose::Write
            | StorageAccessPurpose::Copy
            | StorageAccessPurpose::ValueTransfer
            | StorageAccessPurpose::Member
            | StorageAccessPurpose::Index
            | StorageAccessPurpose::Slice
            | StorageAccessPurpose::Projection => {
                if plan.purpose() != StorageAccessPurpose::Write
                    && let Some((ty, _)) = self.storage.reference_route(plan.access())
                    && let Some(pointee) = crate::representation::reference_target_type(self.request, *ty)
                    && let Some(logical) = self.storage.logical_path(plan.access())
                    && !logical.projections.is_empty()
                    && let Some(ReachedAccess { address: targets, .. }) =
                        targets.filter(|access| access.address.has_values())
                {
                    // Keep the value read from a reference field separate from its slot.
                    for target in targets.targets {
                        self.observe_stored_reference(&mut state.memory, target, logical.clone(), pointee);
                    }
                }
            }
        }

        Ok(())
    }

    pub(super) fn initialize_operation_storage(&self, state: &mut StorageFlowState, operation: AnalysisOperationKind) {
        if matches!(operation, AnalysisOperationKind::AssignmentInstall(_)) {
            return;
        }

        let completes = !matches!(
            operation,
            AnalysisOperationKind::Call { phase: AnalysisCallPhase::Input, .. }
                | AnalysisOperationKind::Result { phase: AnalysisResultPhase::Begin, .. }
        );

        let definitions = self.input.definitions(operation.occurrence());

        let begins = match operation {
            AnalysisOperationKind::Call { phase: AnalysisCallPhase::Attempt, .. }
            | AnalysisOperationKind::Result { phase: AnalysisResultPhase::Production, .. } => return,
            AnalysisOperationKind::Call { phase: AnalysisCallPhase::Completion, .. }
            | AnalysisOperationKind::Result { phase: AnalysisResultPhase::Completion, .. } => false,
            _ => true,
        };

        if !begins {
            if completes {
                for identity in definitions {
                    state.initialization.complete(*identity);
                }
            }

            return;
        }

        for identity in definitions {
            state.memory.begin(*identity);
            state.observed_pattern_bindings.remove(identity);

            // Reserving result storage does not create an owner. A successful commit,
            // including an earlier result yield, establishes its cleanup obligations.
            if completes {
                state.initialization.create(*identity);
            } else {
                state.initialization.remove(*identity);
            }
        }
    }
}
