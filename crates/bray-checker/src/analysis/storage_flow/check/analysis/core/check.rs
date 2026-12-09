use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    AnyBoundNodeId, BoundDependencySubject, BoundExpressionId, CheckedMemoryOperations, CheckedRefinements, Liveness,
    StorageAccessId, StorageFlow, StorageOperationDecision, StorageOperationStatus, StorageOutcomeRows, StoragePlan,
    StorageSuspensionState,
};
use bray_symbols::CallableSignatureQuery;

use crate::{CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView};

use super::super::super::availability::storage_is_recovered;
use crate::analysis::fixed_point::{FixedPointOutcome, FixedPointResult, solve_fixed_point_with};
use crate::analysis::id::{AnalysisBlockId, AnalysisEdgeId, AnalysisOperationId};
use crate::analysis::model::{AnalysisBlock, AnalysisOperationKind, ControlFlowGraph};
use crate::analysis::reachability::ReachabilityResult;
use crate::analysis::storage_flow::model::{
    StorageFlowDomain, StorageFlowInput, StorageFlowOutcomes, StorageFlowState,
};

use super::super::snapshot::BlockRecords;
use super::collector::{StorageFlowCollector, merge_records, retain_common};

#[expect(
    clippy::too_many_arguments,
    reason = "the analysis consumes correlated durable inputs and one shared control-flow graph"
)]
pub(crate) fn check_storage_flow_with_graph<C>(
    input: &mut StorageFlowInput,
    cleanup_shapes: &mut crate::asynchronous::CleanupShapeResolver<'_, C>,
    request: CheckerUnitView<'_, C>,
    execution: &crate::analysis::guarantee::ExecutionFlowDomain<'_, '_, C>,
    dependencies: &bray_bound_tree::CheckedDependencyContracts,
    values: &crate::dependency::ValueInputs,
    patterns: &bray_bound_tree::CheckedPatterns,
    storage: &StoragePlan,
    liveness: &Liveness,
    refinements: &crate::analysis::refinement::RefinementUniverse,
    memory: &CheckedMemoryOperations,
    graph: &crate::analysis::model::ControlFlowGraph,
    reachability: &ReachabilityResult,
    edge_lifetime_ends: &BTreeMap<AnalysisEdgeId, Vec<BoundDependencySubject>>,
    future_accesses: BTreeMap<bray_bound_tree::BoundExecutionSite, Vec<StorageAccessId>>,
    edge_future_accesses: &BTreeMap<AnalysisEdgeId, Vec<StorageAccessId>>,
    excluded: &BTreeSet<AnalysisEdgeId>,
) -> CheckerOutcome<(StorageFlow, CheckedRefinements, bool), C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    input.update_liveness(storage, liveness, future_accesses);

    let mut entry = StorageFlowState::entry(request.semantic_values(), storage, input);

    let entry_observations = entry.memory.entry_observations(execution.needs_entry_addresses());

    entry.execution = execution.entry_state(&entry_observations);
    entry.reachable = entry.execution.is_some();
    entry.refinements = crate::analysis::refinement::RefinementSet::empty(refinements.len());
    entry.recovered |= refinements.is_recovered();

    let trusted = crate::analysis::guarantee::TrustedChecks::new(execution, entry.execution.as_ref());

    let mut domain = StorageFlowDomain::new(
        graph,
        entry,
        edge_lifetime_ends,
        edge_future_accesses,
        reachability,
        storage,
        liveness,
        refinements,
        memory,
        input,
        request,
        execution,
        dependencies,
        values,
        patterns,
    );

    let mut collector = domain.collector(true);

    collector.trusted = trusted;

    let mut publication = BlockPublication::default();

    let mut reached = BTreeSet::new();

    let transfer = |block: &AnalysisBlock, input: StorageFlowOutcomes| {
        if input.states().next().is_some() {
            reached.insert(block.id());
        }

        publication.transfer(&mut collector, graph, block, input)
    };

    let result = match solve_fixed_point_with(graph, &domain, &request, Some(transfer)) {
        FixedPointOutcome::Complete(result) => result,
        FixedPointOutcome::Cancelled => return CheckerOutcome::Cancelled,
        FixedPointOutcome::ConvergenceInvariantViolated => {
            panic!(
                "finite storage-flow analysis exceeded its convergence bound in {:?}",
                request.unit().key()
            )
        }
    };

    let cyclic = domain.take_cyclic_publications();

    for (id, (checks, records)) in cyclic {
        reached.insert(id);
        collector.merge(checks);
        publication.merge(records);
    }

    let (failure_effects, reached_cleanup_edges, propagation_failure) = domain.into_edge_outcomes();

    if let Some(error) = propagation_failure {
        collector.fail_query(error);
    }

    let failed_invocations = failure_effects
        .keys()
        .map(|edge| match graph.edge(*edge).and_then(|edge| edge.refinement()) {
            Some(crate::analysis::model::AnalysisRefinement::InvocationFailure(occurrence, kind)) => (occurrence, kind),
            _ => unreachable!("reached failure effects belong to an invocation failure edge"),
        })
        .collect::<Vec<_>>();

    collector.publish_failure_effects(graph, failure_effects);

    let (fallthrough, normal, failures) = collector.collect_terminal_outcomes(graph, &result, &reached);

    let mut diagnostics = match std::mem::take(&mut collector.diagnostics).finish(&mut collector) {
        Ok(diagnostics) => diagnostics,
        Err(error) => return CheckerOutcome::from_query_error(error),
    };

    let result_dependencies = match collector.result_dependencies(&mut diagnostics, &normal, &failures) {
        Ok(dependencies) => dependencies,
        Err(CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    };

    let decisions = collector.decisions().collect::<Vec<_>>();
    let memory_decisions = collector.memory_decisions().collect::<Vec<_>>();

    let exits = collector.exits.decisions(storage, dependencies, graph).collect::<Vec<_>>();

    let replacements = collector
        .replacement_decisions()
        .map(|decision| cleanup_shapes.select_replacement_cleanup(storage, decision))
        .collect::<Vec<_>>();

    let targets = collector.take_state_targets();
    let effects = std::mem::take(&mut collector.effects);

    let observations = collector
        .operation_invalidations
        .publish(bray_bound_tree::StorageInvalidation::merge);

    let scopes = observation_scopes(graph, &observations, collector.input_observation_scopes);

    let analysis = StorageFlow::try_new(
        storage.unit(),
        storage.kind(),
        decisions,
        collector.suspensions.into_values(),
        publication.reachable_blocks,
        exits,
        collector.is_recovered
            || storage_is_recovered(storage)
            || liveness.is_recovered()
            || refinements.is_recovered(),
    )
    .and_then(|analysis| {
        analysis.with_conditions(
            publication
                .conditions
                .into_iter()
                .filter_map(|(expression, value)| value.map(|value| (expression, value)))
                .collect(),
        )
    })
    .and_then(|analysis| analysis.with_memory_operations(memory, memory_decisions))
    .and_then(|analysis| analysis.with_replacements(replacements))
    .and_then(|analysis| analysis.with_state_targets(targets))
    .expect("durable storage flow must preserve the checked plan's identities")
    .with_exit_reachability(
        excluded.iter().copied(),
        reached_cleanup_edges.into_iter().filter_map(|edge| {
            let edge = graph.edge(edge).expect("reached cleanup edge belongs to its graph");

            crate::analysis::scope_cleanup_failure(graph, edge)
        }),
        failed_invocations,
    )
    .with_cleanup_entries(collector.exits.into_entries())
    .with_cleanup_remainders(collector.cleanup_remainders)
    .with_entry_observations(entry_observations)
    .with_input_observation_scopes(scopes)
    .with_deferred_calls(collector.deferred_calls)
    .with_call_admissions(collector.value_captures, collector.value_transitions)
    .with_pure_effect_premises(collector.pure_effect_premises)
    .with_operation_invalidations(observations)
    .with_operation_completions(
        collector.normal_completions.publish(bray_bound_tree::StorageCompletion::merge),
        |operation| {
            graph
                .operation(operation)
                .expect("normal completion belongs to its graph")
                .kind()
                .occurrence()
        },
    )
    .with_operation_retirements(collector.operation_retirements)
    .with_capture_retirements(collector.capture_retirements)
    .with_dependencies(
        result_dependencies
            .with_possible_effects(effects)
            .with_synchronous_cleanup(collector.synchronous_cleanup),
    )
    .with_report_collections(collector.report_collections)
    .with_reporting_completions(collector.reporting_completions)
    .with_receiver_cleanup(collector.receiver_cleanup)
    .with_outcome_mutations(collector.outcome_mutations.publish(bray_bound_tree::StorageInvalidation::merge))
    .with_completions(collector.completions.publish(bray_bound_tree::StorageCompletion::merge))
    .with_proven_preconditions(
        collector
            .preconditions
            .into_iter()
            .filter_map(|(site, proven)| proven.then_some(site)),
    );

    match crate::analysis::refinement::publish_refinements(request, graph, refinements, publication.occurrences) {
        CheckerOutcome::Complete(result) => {
            let (published, additional) = result.into_parts();

            diagnostics.add_range(additional);

            CheckerOutcome::complete((analysis, published, fallthrough), diagnostics)
        }
        CheckerOutcome::Cancelled => CheckerOutcome::Cancelled,
        CheckerOutcome::UpstreamFailure(error) => CheckerOutcome::UpstreamFailure(error),
    }
}

fn observation_scopes(
    graph: &ControlFlowGraph,
    observations: &BTreeMap<(AnalysisOperationId, StorageOutcomeRows), bray_bound_tree::StorageInvalidation>,
    input_scopes: BlockRecords<bray_bound_tree::BoundExecutionSite, bray_bound_tree::StorageMutationScope>,
) -> BTreeMap<bray_bound_tree::BoundExecutionSite, bray_bound_tree::StorageMutationScope> {
    let mut scopes = BTreeMap::new();

    for ((operation, _), effects) in observations {
        let site = graph
            .operation(*operation)
            .expect("checked operation belongs to its graph")
            .kind()
            .occurrence();

        let scope = effects.mutation_scope();

        scopes
            .entry(site)
            .and_modify(|current: &mut bray_bound_tree::StorageMutationScope| *current = (*current).max(scope))
            .or_insert(scope);
    }

    scopes.extend(input_scopes.publish(|scope, incoming| *scope = (*scope).max(*incoming)));

    scopes
}

#[derive(Default)]
pub(in crate::analysis::storage_flow) struct BlockPublication {
    reachable_blocks: BTreeSet<bray_bound_tree::BoundBlockId>,
    occurrences: BTreeMap<AnyBoundNodeId, crate::analysis::refinement::RefinementSet>,
    conditions: BTreeMap<BoundExpressionId, Option<bool>>,
}

impl BlockPublication {
    pub(in crate::analysis::storage_flow) fn transfer<C: CheckerRequestContext + ?Sized>(
        &mut self,
        collector: &mut StorageFlowCollector<'_, C>,
        graph: &ControlFlowGraph,
        block: &AnalysisBlock,
        mut outcomes: StorageFlowOutcomes,
    ) -> StorageFlowOutcomes {
        collector.enter_block(block);

        for state in outcomes.states() {
            collector.report_collections.extend(state.pending_report_boundaries());
        }

        for operation in block.operations() {
            let operation = graph.operation(*operation).expect("storage-flow block retains its operation");

            if outcomes.states().next().is_none() {
                break;
            }

            if let AnalysisOperationKind::Bound(AnyBoundNodeId::Block(block)) = operation.kind() {
                self.reachable_blocks.insert(block);
            }

            if let AnalysisOperationKind::Bound(AnyBoundNodeId::Expression(expression)) = operation.kind()
                && (matches!(
                    collector.request.view().expression(expression),
                    Some(bray_bound_tree::BoundExpression::AnonymousCallable(_))
                ) || matches!(
                    collector.execution.semantics.selections().expression(expression),
                    Some(bray_bound_tree::SemanticSelection::CallableReference(_))
                ))
            {
                collector.diagnostics.record_callable_cleanup(expression);
            }

            for state in outcomes.states() {
                record_node_refinements(&mut self.occurrences, operation.kind(), &state.refinements);
            }

            outcomes.apply_operation(collector, block.id(), operation);
        }

        for state in outcomes.states() {
            collector.report_collections.extend(state.pending_report_boundaries());

            collector.collect_conditions(state, block, graph, &mut self.conditions);
        }

        outcomes
    }

    fn merge(&mut self, incoming: Self) {
        self.reachable_blocks.extend(incoming.reachable_blocks);

        merge_records(&mut self.occurrences, incoming.occurrences, |known, incoming| {
            known.intersect(&incoming);
        });

        merge_records(&mut self.conditions, incoming.conditions, retain_common);
    }
}

fn record_node_refinements(
    occurrences: &mut BTreeMap<AnyBoundNodeId, crate::analysis::refinement::RefinementSet>,
    operation: AnalysisOperationKind,
    refinements: &crate::analysis::refinement::RefinementSet,
) {
    if matches!(
        operation,
        AnalysisOperationKind::Result {
            phase: crate::analysis::model::AnalysisResultPhase::Begin
                | crate::analysis::model::AnalysisResultPhase::Production,
            ..
        } | AnalysisOperationKind::ScopedResult(_)
    ) {
        return;
    }

    occurrences
        .entry(operation.node())
        .and_modify(|known| {
            known.intersect(refinements);
        })
        .or_insert_with(|| refinements.clone());
}

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    fn publish_failure_effects(
        &mut self,
        graph: &ControlFlowGraph,
        failure_effects: BTreeMap<AnalysisEdgeId, Vec<super::super::failures::FailureEdgeEffects>>,
    ) {
        for (edge, records) in failure_effects {
            let edge = graph.edge(edge).expect("failure edge belongs to its graph");

            let Some(crate::analysis::model::AnalysisRefinement::InvocationFailure(occurrence, kind)) =
                edge.refinement()
            else {
                unreachable!("performed failure effects belong to an invocation failure edge");
            };

            let source = graph.block(edge.source()).expect("failure edge retains its source");

            self.enter_block(source);

            for record in records {
                self.publish_failure_edge(edge.id(), occurrence, kind, record);
            }
        }
    }

    fn collect_terminal_outcomes<'solved>(
        &mut self,
        graph: &ControlFlowGraph,
        result: &'solved FixedPointResult<StorageFlowOutcomes>,
        reached: &BTreeSet<AnalysisBlockId>,
    ) -> (
        bool,
        Vec<&'solved StorageFlowState>,
        Vec<(&'solved StorageFlowState, bray_symbols::DependencyFailureKind)>,
    ) {
        let mut completed = Vec::new();
        let mut failures = Vec::new();

        let normal = graph.completion_exits().map(|exit| exit.block()).collect::<BTreeSet<_>>();

        let abnormal = graph
            .abnormal_exits()
            .map(|exit| {
                let kind = exit.kind().failure_kind().expect("abnormal exit retains its kind");

                (exit.block(), kind)
            })
            .collect::<BTreeMap<_, _>>();

        for block in graph.blocks() {
            self.enter_block(block);

            if !reached.contains(&block.id()) {
                self.collect_unreachable_suspensions(graph, block);

                continue;
            }

            let Some(output) = result.output(block.id()) else {
                assert!(
                    !normal.contains(&block.id()) && !abnormal.contains_key(&block.id()),
                    "a terminal block must retain its solved output"
                );

                continue;
            };

            for state in output.states() {
                if normal.contains(&block.id()) {
                    completed.push(state);
                } else if let Some(kind) = abnormal.get(&block.id()) {
                    let kind = state
                        .cleanup
                        .as_ref()
                        .map_or(*kind, crate::analysis::outcomes::CleanupProgress::failure);

                    failures.push((state, kind));
                }
            }
        }

        let fallthrough = graph.completion_exits().any(|exit| {
            exit.kind() == crate::analysis::model::AnalysisExitKind::NormalFallthrough
                && result
                    .output(exit.block())
                    .is_some_and(|outcomes| outcomes.states().any(|state| !state.recovered))
        });

        (fallthrough, completed, failures)
    }

    fn collect_conditions(
        &self,
        state: &StorageFlowState,
        block: &crate::analysis::model::AnalysisBlock,
        graph: &crate::analysis::model::ControlFlowGraph,
        conditions: &mut BTreeMap<BoundExpressionId, Option<bool>>,
    ) {
        for edge in block.successors().iter().filter_map(|edge| graph.edge(*edge)) {
            if let Some(crate::analysis::model::AnalysisRefinement::Condition { expression, .. }) = edge.refinement() {
                let (_, _, value) = self.execution.condition_evidence(
                    state.execution.as_ref().expect("reachable storage state has execution facts"),
                    expression,
                );

                conditions
                    .entry(expression)
                    .and_modify(|known| retain_common(known, value))
                    .or_insert(value);
            }
        }
    }

    fn collect_unreachable_suspensions(
        &mut self,
        graph: &crate::analysis::model::ControlFlowGraph,
        block: &crate::analysis::model::AnalysisBlock,
    ) {
        for operation in block.operations() {
            if let Some(occurrence) = graph
                .operation(*operation)
                .expect("storage-flow block retains its operation")
                .suspension()
            {
                self.suspensions
                    .entry(occurrence)
                    .or_insert_with(|| StorageSuspensionState::unreachable(occurrence));
            }
        }
    }

    fn decisions(&self) -> impl Iterator<Item = StorageOperationDecision> + '_ {
        self.storage.access_plans().iter().copied().map(|plan| {
            StorageOperationDecision::new(
                plan,
                self.storage.effective_purpose(plan),
                self.storage.borrow_for_plan(plan),
                self.statuses.get(&plan).copied().unwrap_or(StorageOperationStatus::Unreachable),
            )
        })
    }
}
