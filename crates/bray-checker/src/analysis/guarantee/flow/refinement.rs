use super::super::super::model::{AnalysisEdge, AnalysisPropagationOutcome, AnalysisRefinement};
use super::super::state::ExecutionState;
use super::model::ExecutionFlowDomain;
use crate::{CheckerRequestContext, ExecutionCondition};
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, Refinement, RefinementKind, SelectedPropagation, SelectedPropagationBoundary,
    SemanticSelection, StorageProjection,
};
use std::sync::Arc;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn assume_patterns<'a>(
        &self,
        state: &mut ExecutionState,
        refinements: impl Iterator<Item = &'a Refinement>,
    ) -> bool {
        let mut changed = false;

        for refinement in refinements {
            let RefinementKind::Pattern { subject, predicate, access, value, .. } = refinement.kind() else {
                continue;
            };

            let ty = self
                .storage
                .access(access)
                .expect("checked pattern retains its subject")
                .reached_type();

            let Some((operator, expected)) =
                crate::execution_guarantees::pattern_value(self.request.semantic_values(), ty, predicate)
            else {
                continue;
            };

            let condition = ExecutionCondition::pattern(self.storage_value(state, subject, access), operator, expected);

            if !state.ordinary_proof().can_assume(&condition, value) {
                return false;
            }

            condition.assume(value, &mut state.assumptions);

            changed = true;
        }

        if changed {
            self.refine_witnesses(state);
        }

        true
    }

    pub(in crate::analysis::guarantee) fn refine_witnesses(&self, state: &mut ExecutionState) {
        state.refine_witnesses();

        if self.dependencies.condition_references().is_empty() {
            return;
        }

        let (trusted, ordinary, proofs) = (&mut state.trusted_assumptions, &state.assumptions, &state.proofs);

        state.witnesses.update_values(|_, witness| {
            if !witness.available {
                return;
            }

            let mut derived = Vec::new();
            let proof = proofs.proof(trusted, ordinary);

            for (condition, guarantee) in &witness.conditions {
                if proof.decide(condition) != Some(true) {
                    continue;
                }

                let normalized =
                    condition.with_reference_origins(self.request.semantic_values(), self.dependencies, ordinary);

                if normalized != *condition {
                    derived.push((normalized, guarantee.witness, guarantee.addresses.clone()));
                }
            }

            for (condition, owning, addresses) in derived {
                witness.carry(&condition, owning, &addresses);
                condition.assume(true, trusted);
            }
        });
    }
    pub(super) fn branch_condition(
        &self,
        state: &ExecutionState,
        edge: &AnalysisEdge,
    ) -> Option<(ExecutionCondition, bool)> {
        match edge.refinement()? {
            AnalysisRefinement::InvocationPresence(invocation, present) => {
                let access = self
                    .storage
                    .invocation_result(invocation)
                    .expect("protocol presence has its actual result");

                let ty = self
                    .storage
                    .access(access)
                    .expect("protocol result retains its type")
                    .reached_type();

                let (_, absent) = crate::execution_guarantees::pattern_value(
                    self.request.semantic_values(),
                    ty,
                    bray_bound_tree::PatternPredicate::NullableAbsent,
                )
                .expect("next result is nullable");

                Some((
                    ExecutionCondition::pattern(
                        self.invocation_value(state, invocation),
                        bray_bound_tree::BoundOperator::Equal,
                        absent,
                    ),
                    !present,
                ))
            }
            AnalysisRefinement::InvocationBoolean(invocation, value) => Some((
                self.invocation_value(state, invocation)
                    .project(bray_bound_tree::StorageProjection::NullableValue),
                value,
            )),
            AnalysisRefinement::InvocationVariant(invocation, variant) => {
                Some((self.invocation_value(state, invocation).matches_variant(variant), true))
            }
            AnalysisRefinement::PatternOutcome { subject, pattern, value } => {
                let meaning = self.pattern_conditions.get(&pattern)?;

                Some((meaning.condition(&self.value(state, subject)), value))
            }
            AnalysisRefinement::PropagationOutcome { expression, outcome } => {
                let bray_bound_tree::SemanticSelection::Propagation(selection) = self
                    .semantics
                    .selections()
                    .expression(expression)
                    .expect("checked propagation retains its selection")
                else {
                    unreachable!("propagation edge requires a propagation selection")
                };

                let Some(BoundExpression::Structured(operation)) = self.request.view().expression(expression) else {
                    unreachable!("propagation edge requires a structured expression")
                };

                let subject = *operation.operands().first().expect("propagation retains its operand");

                match outcome.variant(selection) {
                    Some((variant, matches)) => Some((self.value(state, subject).matches_variant(variant), matches)),
                    None => {
                        let (_, absent) = crate::execution_guarantees::pattern_value(
                            self.request.semantic_values(),
                            self.semantics
                                .types()
                                .expression(subject)
                                .expect("nullable propagation retains its operand type")
                                .ty(),
                            bray_bound_tree::PatternPredicate::NullableAbsent,
                        )
                        .expect("nullable propagation has an absence value");

                        Some((
                            ExecutionCondition::pattern(
                                self.value(state, subject),
                                bray_bound_tree::BoundOperator::Equal,
                                absent,
                            ),
                            outcome == AnalysisPropagationOutcome::Failure,
                        ))
                    }
                }
            }
            _ => None,
        }
    }
    pub(super) fn propagate_result(&self, state: &mut ExecutionState, expression: BoundExpressionId) {
        let Some(SemanticSelection::Propagation(selection)) = self.semantics.selections().expression(expression) else {
            unreachable!("propagation edge retains its checked selection");
        };

        let value = match selection {
            SelectedPropagation::CurrentRun { .. } => return,
            SelectedPropagation::Nullable { result_type, .. } => {
                crate::execution_guarantees::pattern_value(
                    self.request.semantic_values(),
                    *result_type,
                    bray_bound_tree::PatternPredicate::NullableAbsent,
                )
                .expect("nullable propagation has an absence value")
                .1
            }
            SelectedPropagation::Result { error_conversion, error: (variant, field), .. } => {
                let Some(BoundExpression::Structured(operation)) = self.request.view().expression(expression) else {
                    unreachable!("propagation retains its structured expression");
                };

                let subject = *operation.operands().first().expect("propagation retains its operand");

                let projection = StorageProjection::ActiveUnionPayloadField { variant: *variant, field: *field };

                let payload = match error_conversion.target() {
                    bray_bound_tree::ConversionTarget::Identity
                    | bray_bound_tree::ConversionTarget::CallableContract => {
                        self.value(state, subject).project(projection)
                    }
                    bray_bound_tree::ConversionTarget::NullablePresent => {
                        self.value(state, subject).project(projection).present()
                    }
                    // A value-changing conversion owns a new result. Its selected tag is known,
                    // but the source payload's properties do not automatically hold afterward.
                    _ => ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
                        .project(projection),
                };

                ExecutionCondition::constructed(
                    ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(
                        *variant,
                        Arc::new(ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))),
                    )),
                    vec![(projection, payload)].into(),
                )
            }
        };

        match selection.boundary().expect("ordinary propagation retains its result boundary") {
            SelectedPropagationBoundary::Callable => self.publish_return(state, value),
            SelectedPropagationBoundary::YieldRegion(_) => {
                let target = self
                    .yield_targets
                    .get(&expression)
                    .expect("propagation retains its selected yield target");

                self.produce_region_result(state, *target, value);
            }
        }
    }

    pub(in crate::analysis) fn condition_evidence(
        &self,
        state: &ExecutionState,
        expression: BoundExpressionId,
    ) -> (ExecutionCondition, ExecutionCondition, Option<bool>) {
        let condition = state
            .expressions
            .get(&expression)
            .or_else(|| state.pending_results.get(&expression))
            .cloned()
            .unwrap_or_else(|| {
                match self.request.view().expression(expression) {
                    // These CFG results have begun but do not exist until their
                    // outcome edge publishes the completed Boolean.
                    Some(BoundExpression::Binary(binary))
                        if matches!(
                            binary.operator(),
                            bray_bound_tree::BoundOperator::LogicalAnd | bray_bound_tree::BoundOperator::LogicalOr
                        ) =>
                    {
                        ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
                    }
                    Some(BoundExpression::Unary(unary))
                        if unary.operator() == bray_bound_tree::BoundOperator::LogicalNot =>
                    {
                        ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
                    }
                    Some(BoundExpression::Structured(condition))
                        if condition.kind() == bray_bound_tree::BoundStructuredExpressionKind::Condition =>
                    {
                        ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
                    }
                    _ => self.value(state, expression),
                }
            });

        // Branches inspect Boolean truth, not ownership identity. Use checked
        // equalities to observe a call result through its immutable input snapshot.
        let equalities = state.proofs.equalities(&state.assumptions, Some(expression));
        let observed = condition.with_equalities(&equalities);

        let value = self
            .checked_body
            .map(bray_bound_tree::CheckedBodySemantics::storage_flow)
            .and_then(|flow| flow.condition_value(expression))
            .or_else(|| observed.prove_ordinary(&state.assumptions, Some(&state.proofs)));

        // Preserve the evaluated condition across joins. Substitution can differ
        // between the first loop iteration and subsequent visits to the same branch.
        (condition, observed, value)
    }

    pub(in crate::analysis) fn refine_edge(&self, state: &mut ExecutionState, edge: &AnalysisEdge) -> bool {
        if self.excluded_edges.contains(&edge.id()) {
            return false;
        }

        if let Some(AnalysisRefinement::InvocationEntry { invocation, admitted }) = edge.refinement()
            && !self.refine_invocation_entry(state, invocation, admitted)
        {
            return false;
        }

        if let Some(AnalysisRefinement::InvocationCompletion(invocation)) = edge.refinement() {
            let possible = self.normal_completion(state, invocation);

            if !possible {
                return false;
            }
        }

        if let Some(AnalysisRefinement::TrustBoundary(expression)) = edge.refinement() {
            state.trust_boundaries.insert(expression);
        }

        if let Some(AnalysisRefinement::Condition { expression, value }) = edge.refinement() {
            let (condition, observed, known) = self.condition_evidence(state, expression);

            if known.is_some_and(|known| known != value)
                || known.is_none() && !state.ordinary_proof().can_assume(&condition, value)
            {
                return false;
            }

            // Keep both the stable evaluated branch and its checked Boolean meaning.
            // The latter exposes conjunctions carried by completion observations.
            observed.assume(value, &mut state.assumptions);

            let prospective =
                condition == ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression));

            condition.assume(value, &mut state.assumptions);

            if !state.expressions.contains_key(&expression)
                && !state.pending_results.contains_key(&expression)
                && prospective
            {
                // A prospective Boolean has no owner or initialized storage.
                // This outcome is its first actual value, published by Result Completion.
                state.pending_results.insert(
                    expression,
                    ExecutionCondition::new(crate::ExecutionConditionKind::Boolean(value)),
                );
            }
        }

        if let Some((condition, value)) = self.branch_condition(state, edge) {
            if !state.ordinary_proof().can_assume(&condition, value) {
                return false;
            }

            condition.assume(value, &mut state.assumptions);
        }

        if let Some(AnalysisRefinement::PropagationOutcome { expression, outcome }) = edge.refinement() {
            use crate::analysis::model::AnalysisPropagationOutcome;

            if outcome == AnalysisPropagationOutcome::Failure {
                self.propagate_result(state, expression);
            }

            if matches!(
                outcome,
                AnalysisPropagationOutcome::Failure | AnalysisPropagationOutcome::RunFailure(_)
            ) {
                self.consume_value_slots(
                    state,
                    expression.into(),
                    bray_bound_tree::StorageValueConsumptionPhase::Completion,
                );
            }
        }

        if let Some(AnalysisRefinement::CaughtResult { expression, outcome }) = edge.refinement() {
            self.complete_caught_result(state, expression, outcome);
        }

        self.refine_witnesses(state);
        self.retain_successor_values(state, edge);

        true
    }
}
