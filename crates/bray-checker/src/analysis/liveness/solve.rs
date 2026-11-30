use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundDependencySubject, BoundExecutionSite, LastUse, LiveAcrossScope, LiveAcrossSuspension,
    Liveness, StorageAccessId, StoragePlan,
};
use bray_symbols::CallableSignatureQuery;

use crate::analysis::fixed_point::{
    FixedPointDomain, FixedPointOutcome, FixedPointResult, solve_fixed_point,
};
use crate::analysis::id::AnalysisEdgeId;
use crate::analysis::model::{
    AnalysisBlock, AnalysisEdgeKind, AnalysisOperation, AnalysisOperationKind,
    AnalysisScopeExitPhase, ControlFlowGraph,
};
use crate::analysis::reachability::ReachabilityResult;
use crate::{CheckerOutcome, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView};

use super::domain::{SetLiveness, SetTransfer};
use super::effects::OperationEffects;

type EdgeLifetimeEnds = BTreeMap<AnalysisEdgeId, Vec<BoundDependencySubject>>;
type FutureAccesses = BTreeMap<BoundExecutionSite, Vec<StorageAccessId>>;
type EdgeFutureAccesses = BTreeMap<AnalysisEdgeId, Vec<StorageAccessId>>;

pub(crate) fn analyze_storage_liveness_with_graph<C>(
    request: CheckerUnitView<'_, C>,
    effects: &OperationEffects,
    storage: &StoragePlan,
    graph: &ControlFlowGraph,
    reachability: &ReachabilityResult,
) -> CheckerOutcome<(Liveness, EdgeLifetimeEnds, FutureAccesses, EdgeFutureAccesses), C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let domain = storage_domain(graph, reachability, effects);

    let result = match solve_fixed_point(graph, &domain, &request) {
        FixedPointOutcome::Complete(result) => result,
        FixedPointOutcome::Cancelled => {
            return CheckerOutcome::Cancelled;
        }
        FixedPointOutcome::ConvergenceInvariantViolated => {
            panic!("finite liveness analysis exceeded its convergence bound")
        }
    };

    let liveness = collect_liveness(
        graph,
        reachability,
        effects,
        domain.universe(),
        &result,
        &domain,
        storage.kind(),
    );

    match liveness {
        Ok((liveness, future_accesses)) => {
            let (edge_lifetime_ends, edge_future_accesses) =
                collect_edge_lifetime_ends(graph, reachability, effects, &domain, &result);

            CheckerOutcome::without_diagnostics((
            liveness,
            edge_lifetime_ends,
            future_accesses,
            edge_future_accesses,
        ))
        }
        Err(error) => {
            panic!(
                "Durable liveness construction rejected one exact relationship. in analyze_storage_liveness_with_graph, value0: {:?}",
                error
            )
        }
    }
}

fn storage_domain<'a>(
    graph: &ControlFlowGraph,
    reachability: &'a ReachabilityResult,
    effects: &OperationEffects,
) -> SetLiveness<'a, BoundDependencySubject> {
    SetLiveness::new(
        Some(reachability),
        graph
            .blocks()
            .iter()
            .map(|block| block_transfer(graph, block, effects))
            .collect(),
        // Recovery needs the full immutable subject universe independently of effect preparation.
        effects.universe.clone(),
    )
}

fn block_transfer(
    graph: &ControlFlowGraph,
    block: &AnalysisBlock,
    effects: &OperationEffects,
) -> SetTransfer<BoundDependencySubject> {
    let mut transfer = SetTransfer::default();

    for id in block.operations().iter().rev() {
        let operation = graph
            .operation(*id)
            .expect("liveness block retains its operation");

        transfer_operation(
            &mut transfer.generated,
            operation,
            effects,
            &effects.universe,
        );

        if OperationEffects::operation_requires_conservative_liveness(operation) {
            transfer.killed.clear();
        } else if let Some(effect) = effects.operation_effect(operation) {
            transfer.killed.extend(effect.definitions().copied());
        }
    }

    transfer
}

fn transfer_operation(
    state: &mut BTreeSet<BoundDependencySubject>,
    operation: &AnalysisOperation,
    effects: &OperationEffects,
    universe: &BTreeSet<BoundDependencySubject>,
) {
    if OperationEffects::operation_requires_conservative_liveness(operation) {
        state.extend(universe.iter().copied());

        return;
    }

    if let AnalysisOperationKind::ScopeExit {
        scope,
        exit,
        phase,
        preserves_exit_value,
        ..
    } = operation.kind()
    {
        if phase == AnalysisScopeExitPhase::LifecycleResolution {
            state.extend(effects.retained_at_exit(scope, exit, preserves_exit_value));
        }

        return;
    }

    let Some(effect) = effects.operation_effect(operation) else {
        return;
    };

    state.retain(|subject| !effect.defines(subject));
    state.extend(effect.uses().copied());
}

fn collect_liveness(
    graph: &ControlFlowGraph,
    reachability: &ReachabilityResult,
    effects: &OperationEffects,
    universe: &BTreeSet<BoundDependencySubject>,
    result: &FixedPointResult<BTreeSet<BoundDependencySubject>>,
    domain: &SetLiveness<'_, BoundDependencySubject>,
    kind: bray_bound_tree::BoundUnitKind,
) -> Result<(Liveness, FutureAccesses), bray_bound_tree::LivenessBuildError> {
    let mut last_uses = Vec::new();
    let mut continuing_uses = BTreeSet::new();
    let mut future_accesses = BTreeMap::<_, BTreeSet<_>>::new();
    let mut live_across_scopes = Vec::new();
    let mut live_across_suspensions = Vec::new();
    let mut is_recovered = false;

    for block in graph.blocks() {
        if !reachability.is_block_reachable(block.id()) {
            continue;
        }

        let live_out = result
            .state(block.id())
            .expect("reachable liveness block has a solved state");

        let mut state = live_out.clone();

        for operation in block.operations().iter().rev() {
            let operation = graph
                .operation(*operation)
                .expect("liveness block retains its operation");

            if let AnalysisOperationKind::ScopeExit {
                scope: block,
                exit,
                phase: AnalysisScopeExitPhase::LifecycleResolution,
                preserves_exit_value,
                ..
            } = operation.kind()
            {
                let retained = state.iter().copied().chain(
                    effects.retained_at_exit(block, exit, preserves_exit_value),
                );

                for subject in retained {
                    live_across_scopes.push(LiveAcrossScope::new(block, exit, subject));

                    if let Some(occurrence) = operation.cleanup_suspension() {
                        live_across_suspensions
                            .push(LiveAcrossSuspension::new(occurrence, subject));
                    }
                }
            }

            if !matches!(operation.kind(), AnalysisOperationKind::ScopeExit { .. })
                && let Some(occurrence) = operation.suspension()
            {
                live_across_suspensions.extend(
                    state
                        .iter()
                        .copied()
                        .chain(
                            effects
                                .effect(operation.kind().node())
                                .into_iter()
                                .flat_map(|effect| effect.uses.iter().copied()),
                        )
                        .map(|subject| LiveAcrossSuspension::new(occurrence, subject)),
                );
            }

            if OperationEffects::operation_requires_conservative_liveness(operation) {
                is_recovered = true;
            } else if let Some(effect) = effects.operation_effect(operation) {
                is_recovered |= effects.recovered_nodes.contains(&operation.kind().node());

                for subject in effect.retirement_subjects() {
                    let last_use = LastUse::new(*subject, operation.kind().occurrence());

                    if state.contains(subject) {
                        continuing_uses.insert(last_use);
                    } else {
                        if matches!(subject, BoundDependencySubject::BorrowCapability(_)) {
                            future_accesses.entry(operation.kind().occurrence()).or_default()
                                .extend(state.iter().filter_map(|subject| match subject {
                                    BoundDependencySubject::StorageAccess(access) => Some(*access),
                                    _ => None,
                                }));
                        }

                        last_uses.push(last_use);
                    }
                }
            }

            transfer_operation(&mut state, operation, effects, universe);
        }
    }

    // One source occurrence can execute on normal and abnormal cleanup paths.
    // Its published retirement decision must hold at every reachable graph occurrence.
    last_uses.retain(|last_use| !continuing_uses.contains(last_use));

    if graph.edges().iter().any(|edge| {
        reachability.is_edge_reachable(edge.id()) && edge.kind() == AnalysisEdgeKind::Recovery
    }) {
        is_recovered = true;
    }

    let liveness = Liveness::try_new(
        graph.unit(),
        kind,
        last_uses,
        FixedPointDomain::transfer(
            domain,
            graph
                .block(graph.entry())
                .expect("canonical graph must contain its entry"),
            result
                .state(graph.entry())
                .expect("entry block must have a solved state"),
        )
        .into_iter()
        .filter_map(|subject| match subject {
            BoundDependencySubject::Storage(identity) => Some(identity),
            _ => None,
        }),
        live_across_scopes,
        live_across_suspensions,
        effects
            .owner_dependencies
            .iter()
            .flat_map(|(expression, subjects)| {
                subjects
                    .iter()
                    .copied()
                    .map(|subject| bray_bound_tree::OwnerRetention::new(*expression, subject))
            }),
        is_recovered,
    )?;

    Ok((liveness, future_accesses.into_iter()
        .map(|(site, accesses)| (site, accesses.into_iter().collect())).collect()))
}

fn collect_edge_lifetime_ends(
    graph: &ControlFlowGraph,
    reachability: &ReachabilityResult,
    effects: &OperationEffects,
    domain: &SetLiveness<'_, BoundDependencySubject>,
    result: &FixedPointResult<BTreeSet<BoundDependencySubject>>,
) -> (EdgeLifetimeEnds, EdgeFutureAccesses) {
    let mut ends = BTreeMap::new();
    let mut future_accesses = BTreeMap::new();

    for target in graph.blocks() {
        if !reachability.is_block_reachable(target.id()) {
            continue;
        }

        let live_out = result
            .state(target.id())
            .expect("solved block must have a liveness state");

        let live_in = FixedPointDomain::transfer(domain, target, live_out);

        for edge in target.predecessors().iter().map(|id| {
            graph
                .edge(*id)
                .expect("liveness predecessor edge belongs to its graph")
        }) {
            if !reachability.is_edge_reachable(edge.id()) {
                continue;
            }

            let source_live_out = result
                .state(edge.source())
                .expect("solved predecessor must have a liveness state");

            use crate::analysis::model::AnalysisRefinement;

            let failed_invocation = match edge.refinement() {
                Some(AnalysisRefinement::InvocationFailure(invocation, _)) => {
                    Some((invocation, Some(bray_bound_tree::StorageValueConsumptionPhase::Admission)))
                }
                Some(AnalysisRefinement::InvocationEntry { invocation, admitted: false }
                    | AnalysisRefinement::InvocationBackingFailure(invocation)
                    | AnalysisRefinement::CleanupAdmissionFailure(invocation)) => {
                    Some((invocation, None))
                }
                _ => None,
            };

            // Admission and invocation failure bypass normal-completion retirement.
            let failed_call_uses = failed_invocation
                .into_iter()
                .flat_map(|(invocation, consumption)| effects.failed_invocation_subjects(invocation, consumption));

            let mut subjects = source_live_out
                .iter()
                .chain(failed_call_uses)
                .filter(|subject| {
                    matches!(
                        subject,
                        BoundDependencySubject::Storage(_)
                            | BoundDependencySubject::BorrowCapability(_)
                    ) && !live_in.contains(subject)
                })
                .copied()
                .collect::<Vec<_>>();

            subjects.sort_unstable();
            subjects.dedup();

            if !subjects.is_empty() {
                ends.insert(edge.id(), subjects);

                future_accesses.insert(edge.id(), live_in.iter().filter_map(|subject| match subject {
                    BoundDependencySubject::StorageAccess(access) => Some(*access),
                    _ => None,
                }).collect());
            }
        }
    }

    (ends, future_accesses)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_bound_tree::{
        AnyBoundNodeId, BorrowCapabilityOrigin, BoundArgument, BoundCallExpression,
        BoundDependencySubject, BoundErrorExpression, BoundExpression, BoundExpressionId,
        BoundNodeOrigin, BoundUnit, BoundUnitId, CheckedMemoryOperations, PlannedBorrowCapability,
        StorageAccess, StorageAccessPurpose, StorageAccessRoot, StorageIdentity,
        StoragePlanBuilder,
    };
    use bray_symbols::BorrowKind;

    use super::{OperationEffects, transfer_operation};
    use crate::analysis::id::{AnalysisOperationId, ProgramPointId};
    use crate::analysis::model::{AnalysisOperation, AnalysisOperationKind};
    use crate::test_support::{callable_key, error_type, expression_unit, push_expression};

    #[test]
    fn storage_plans_produce_exact_uses_and_definitions() {
        let unit = BoundUnitId::new(7);

        let (bound_unit, expression, origin) = test_expression(unit);

        let mut builder =
            StoragePlanBuilder::new(unit, bray_bound_tree::BoundUnitKind::CallableBody);

        let Ok(storage) = builder.push_identity(StorageIdentity::Temporary(expression)) else {
            panic!("test storage identity must be valid");
        };

        let access = StorageAccess::new(
            StorageAccessRoot::Storage(storage),
            [],
            error_type(),
            origin.source_anchor(),
            false,
        );

        let Ok(access) = builder.push_access(access) else {
            panic!("test storage access must be valid");
        };

        if builder
            .plan_access(
                expression.into(),
                expression,
                StorageAccessPurpose::Read,
                access,
            )
            .is_err()
        {
            panic!("test access plan must be valid");
        }

        let memory = empty_memory_operations(unit);
        let effects = OperationEffects::from_storage_plan(&bound_unit, &builder.finish(), &memory);
        let node = AnyBoundNodeId::Expression(expression);

        let Some(effect) = effects.effect(node) else {
            panic!("planned access must produce one operation effect");
        };

        assert_eq!(
            effect.uses,
            BTreeSet::from([
                BoundDependencySubject::Storage(storage),
                BoundDependencySubject::StorageAccess(access),
            ])
        );

        assert_eq!(
            effect.definitions,
            BTreeSet::from([
                BoundDependencySubject::Storage(storage),
                BoundDependencySubject::StorageAccess(access),
            ])
        );
    }

    #[test]
    fn fresh_accesses_and_temporaries_are_not_live_before_creation() {
        for temporary in [false, true] {
            let unit = BoundUnitId::new(18);

            let (bound_unit, expression, origin) = test_expression(unit);

            let mut builder = StoragePlanBuilder::new(unit, bound_unit.key().kind());

            let provenance = if temporary {
                StorageIdentity::Temporary(expression)
            } else {
                StorageIdentity::CompilerCreated(origin)
            };

            let identity = builder
                .push_identity(provenance)
                .expect("test identity must build");

            let access = builder
                .push_access(StorageAccess::new(
                    StorageAccessRoot::Storage(identity),
                    [],
                    error_type(),
                    origin.source_anchor(),
                    false,
                ))
                .expect("test access must build");

            builder
                .plan_access(
                    expression.into(),
                    expression,
                    StorageAccessPurpose::Read,
                    access,
                )
                .expect("test access plan must build");

            let effects = OperationEffects::from_storage_plan(
                &bound_unit,
                &builder.finish(),
                &empty_memory_operations(unit),
            );

            let operation = AnalysisOperation::new(
                AnalysisOperationId::new(unit, 0),
                AnalysisOperationKind::Bound(expression.into()),
                ProgramPointId::from_slot(unit, 0),
                ProgramPointId::from_slot(unit, 1),
            );

            let mut state = BTreeSet::from([
                BoundDependencySubject::Storage(identity),
                BoundDependencySubject::StorageAccess(access),
            ]);

            transfer_operation(&mut state, &operation, &effects, &effects.universe);

            assert_eq!(
                state,
                if temporary {
                    BTreeSet::new()
                } else {
                    BTreeSet::from([BoundDependencySubject::Storage(identity)])
                }
            );
        }
    }

    #[test]
    fn unused_temporary_ranges_do_not_accumulate_in_fixed_point_states() {
        use crate::CheckerUnitView;
        use crate::analysis::assembly::ControlFlowGraphAssembler;
        use crate::analysis::fixed_point::{FixedPointOutcome, solve_fixed_point};
        use crate::analysis::model::{AnalysisEdgeKind, AnalysisExitKind};
        use crate::analysis::reachability::analyze_reachability;
        use crate::test_support::{TestCheckerContext, callable_entry};

        for count in [64, 128, 256, 1024] {
            let (unit, expressions) = expression_unit(BoundUnitId::new(19), |tree, origin| {
                (0..count)
                    .map(|_| {
                        push_expression(
                            tree,
                            BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
                        )
                    })
                    .collect()
            });

            let mut storage = StoragePlanBuilder::new(unit.unit(), unit.key().kind());
            let mut graph = ControlFlowGraphAssembler::new(unit.unit());
            let entry = graph.push_block();
            let mut previous = entry;

            for expression in &expressions {
                let origin = unit
                    .tree()
                    .expression(*expression)
                    .expect("test expression must exist")
                    .origin();

                let identity = storage
                    .push_identity(StorageIdentity::Temporary(*expression))
                    .expect("test identity must build");

                let access = storage
                    .push_access(StorageAccess::new(
                        StorageAccessRoot::Storage(identity),
                        [],
                        error_type(),
                        origin.source_anchor(),
                        false,
                    ))
                    .expect("test access must build");

                storage
                    .plan_access(
                        (*expression).into(),
                        *expression,
                        StorageAccessPurpose::Read,
                        access,
                    )
                    .expect("test access plan must build");

                let block = graph.push_block();

                graph.push_edge(previous, block, AnalysisEdgeKind::Sequential, None);
                graph.push_bound(block, (*expression).into());
                previous = block;
            }

            graph.push_exit(previous, AnalysisExitKind::NormalFallthrough, unit.root().into());

            let graph = graph.finish(entry);
            let storage = storage.finish();

            let effects = OperationEffects::from_storage_plan(
                &unit,
                &storage,
                &empty_memory_operations(unit.unit()),
            );

            let context = TestCheckerContext::new(false);
            let semantic_context = callable_entry(unit.key());
            let request = CheckerUnitView::new(&unit, &semantic_context, &context);

            let reachability =
                analyze_reachability(&graph, request).expect("test graph must be reachable");

            let domain = super::storage_domain(&graph, &reachability, &effects);

            let FixedPointOutcome::Complete(result) = solve_fixed_point(&graph, &domain, &request)
            else {
                panic!("finite temporary ranges must converge");
            };

            let memberships = graph
                .blocks()
                .iter()
                .map(|block| {
                    result
                        .state(block.id())
                        .expect("test block must retain a state")
                        .len()
                })
                .sum::<usize>();

            assert_eq!(
                memberships, 0,
                "identities cannot be live before their defining occurrence"
            );

            let (liveness, _) = super::collect_liveness(
                &graph,
                &reachability,
                &effects,
                &effects.universe,
                &result,
                &domain,
                unit.key().kind(),
            )
            .expect("temporary last uses must validate");

            assert_eq!(
                liveness
                    .last_uses()
                    .iter()
                    .filter(|last_use| matches!(
                        last_use.subject(),
                        BoundDependencySubject::Storage(_)
                    ))
                    .count(),
                count
            );
        }
    }

    #[test]
    fn recovered_storage_accesses_keep_every_known_subject_live() {
        let unit = BoundUnitId::new(8);

        let (bound_unit, expression, origin) = test_expression(unit);

        let mut builder =
            StoragePlanBuilder::new(unit, bray_bound_tree::BoundUnitKind::CallableBody);

        let Ok(storage) = builder.push_identity(StorageIdentity::Temporary(expression)) else {
            panic!("test storage identity must be valid");
        };

        let access = StorageAccess::new(
            StorageAccessRoot::Storage(storage),
            [],
            error_type(),
            origin.source_anchor(),
            true,
        );

        let Ok(access) = builder.push_access(access) else {
            panic!("test storage access must be valid");
        };

        if builder
            .plan_access(
                expression.into(),
                expression,
                StorageAccessPurpose::Read,
                access,
            )
            .is_err()
        {
            panic!("test access plan must be valid");
        }

        let memory = empty_memory_operations(unit);
        let effects = OperationEffects::from_storage_plan(&bound_unit, &builder.finish(), &memory);

        let operation = AnalysisOperation::new(
            AnalysisOperationId::new(unit, 0),
            AnalysisOperationKind::Bound(expression.into()),
            ProgramPointId::from_slot(unit, 0),
            ProgramPointId::from_slot(unit, 1),
        );

        let mut state = BTreeSet::new();

        transfer_operation(&mut state, &operation, &effects, &effects.universe);

        assert_eq!(
            state,
            BTreeSet::from([
                BoundDependencySubject::Storage(storage),
                BoundDependencySubject::StorageAccess(access),
            ])
        );
    }

    #[test]
    fn identity_definitions_follow_their_bound_provenance() {
        let key = callable_key();
        let unit = BoundUnitId::new(9);

        let (_, expression, _) = test_expression(unit);

        let origin = BoundNodeOrigin::source(key.source());
        let identity = StorageIdentity::CompilerCreated(origin);

        assert_eq!(identity.definition_node(), None);

        assert_eq!(
            StorageIdentity::Temporary(expression).definition_node(),
            Some(expression.into())
        );
    }

    #[test]
    fn implicit_invocations_sharing_an_expression_establish_only_their_own_loans() {
        let unit = BoundUnitId::new(35);

        let (bound, expression, origin) = test_expression(unit);

        let mut builder = StoragePlanBuilder::new(unit, bound.key().kind());

        let identity = builder
            .push_identity(StorageIdentity::Temporary(expression))
            .expect("fixture identity must fit its identity space");

        let access = builder
            .push_access(StorageAccess::new(
                StorageAccessRoot::Storage(identity),
                [],
                error_type(),
                origin.source_anchor(),
                false,
            ))
            .expect("fixture access must fit its identity space");

        let sites = [
            bray_bound_tree::BoundExecutionSite::Iterate(expression),
            bray_bound_tree::BoundExecutionSite::Next(expression),
            bray_bound_tree::BoundExecutionSite::CallInput {
                expression,
                ordinal: bray_symbols::SymbolOrdinal::new(0),
            },
            bray_bound_tree::BoundExecutionSite::ScopedEnter(expression),
        ];

        let loans = sites.map(|site| {
            builder
                .push_borrow_capability(PlannedBorrowCapability::new(
                    BorrowCapabilityOrigin::Operation(site),
                    BorrowKind::Mutable,
                    access,
                    None,
                    origin.source_anchor(),
                    false,
                ))
                .expect("fixture borrow capability must fit its identity space")
        });

        let storage = builder.finish();

        let effects =
            OperationEffects::from_storage_plan(&bound, &storage, &empty_memory_operations(unit));

        for (site, loan) in sites.into_iter().zip(loans) {
            let operation = |phase| {
                AnalysisOperation::new(
                    AnalysisOperationId::new(unit, 0),
                    AnalysisOperationKind::Call {
                        invocation: site,
                        phase,
                    },
                    ProgramPointId::from_slot(unit, 0),
                    ProgramPointId::from_slot(unit, 1),
                )
            };

            let input = operation(crate::analysis::model::AnalysisCallPhase::Input);

            let view = effects
                .operation_effect(&input)
                .expect("loan has its exact birth phase");

            assert_eq!(
                view.definitions().copied().collect::<BTreeSet<_>>(),
                BTreeSet::from([BoundDependencySubject::BorrowCapability(loan)])
            );

            let completion = operation(crate::analysis::model::AnalysisCallPhase::Completion);

            let completed = effects
                .operation_effect(&completion)
                .expect("fixture `operation_effect` call must succeed");

            assert!(completed.definitions().next().is_none());
            assert!(view.retirement_subjects().next().is_none());

            let attempt = operation(crate::analysis::model::AnalysisCallPhase::Attempt);

            assert!(
                effects
                    .operation_effect(&attempt)
                    .expect("fixture `operation_effect` call must succeed")
                    .retirement_subjects()
                    .next()
                    .is_none()
            );

            assert!(
                completed
                    .retirement_subjects()
                    .any(|subject| *subject == BoundDependencySubject::BorrowCapability(loan))
            );

            assert_eq!(
                storage
                    .borrow_capability(loan)
                    .expect("fixture `borrow_capability` call must succeed")
                    .occurrence(),
                Some(site)
            );
        }

        let source = effects
            .effect(expression.into())
            .expect("source temporary has a storage birth");

        assert!(
            source
                .definitions
                .contains(&BoundDependencySubject::Storage(identity))
        );

        assert!(
            source
                .definitions
                .iter()
                .all(|subject| !matches!(subject, BoundDependencySubject::BorrowCapability(_)))
        );
    }

    #[test]
    fn calls_retain_borrow_capabilities_created_by_their_inputs() {
        let unit = BoundUnitId::new(10);

        let (bound_unit, expressions) = expression_unit(unit, |tree, origin| {
            let callee = push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            );

            let argument = push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            );

            let call = push_expression(
                tree,
                BoundExpression::Call(BoundCallExpression::pending(
                    origin,
                    callee,
                    [],
                    [BoundArgument::new(argument, None, false)],
                )),
            );

            vec![callee, argument, call]
        });

        let [_, argument, call] = expressions.as_slice() else {
            panic!("test expressions must retain their source order");
        };

        let source = bound_unit
            .tree()
            .expression(*argument)
            .map(BoundExpression::origin)
            .map(BoundNodeOrigin::source_anchor)
            .unwrap_or_else(|| panic!("test argument must retain its source anchor"));

        let mut builder =
            StoragePlanBuilder::new(unit, bray_bound_tree::BoundUnitKind::CallableBody);

        let identity = builder
            .push_identity(StorageIdentity::Temporary(*argument))
            .unwrap_or_else(|error| panic!("test storage identity must build: {error:?}"));

        let access = builder
            .push_access(StorageAccess::new(
                StorageAccessRoot::Storage(identity),
                [],
                error_type(),
                source,
                false,
            ))
            .unwrap_or_else(|error| panic!("test storage access must build: {error:?}"));

        let capability = builder
            .push_borrow_capability(PlannedBorrowCapability::new(
                BorrowCapabilityOrigin::Operation((*argument).into()),
                BorrowKind::Shared,
                access,
                None,
                source,
                false,
            ))
            .unwrap_or_else(|error| panic!("test borrow capability must build: {error:?}"));

        let memory = empty_memory_operations(unit);
        let storage = builder.finish();
        let mut effects = OperationEffects::from_storage_plan(&bound_unit, &storage, &memory);

        let dependencies = bray_bound_tree::CheckedDependencyContracts::try_new(
            &bound_unit,
            &storage,
            [],
            [],
            [],
            [],
            false,
        )
        .expect("test call retains its checked empty dependency table");

        effects.retain_input_dependencies(&bound_unit, &dependencies);

        let Some(effect) = effects.effect(AnyBoundNodeId::Expression(*call)) else {
            panic!("call input retention must produce one operation effect");
        };

        assert!(
            effect
                .uses
                .contains(&BoundDependencySubject::BorrowCapability(capability))
        );
    }

    #[test]
    fn suspended_results_are_defined_only_on_normal_completion() {
        use crate::analysis::model::{AnalysisCallPhase, AnalysisSuspensionKind};

        let unit = BoundUnitId::new(22);

        let (bound_unit, expression, _) = test_expression(unit);

        let mut builder = StoragePlanBuilder::new(unit, bound_unit.key().kind());

        let identity = builder
            .push_identity(StorageIdentity::Temporary(expression))
            .expect("fixture identity must fit its identity space");

        let subject = BoundDependencySubject::Storage(identity);

        let cursor = builder
            .push_identity(StorageIdentity::InvocationResult(
                bray_bound_tree::BoundExecutionSite::Iterate(expression),
            ))
            .expect("fixture identity must fit its identity space");

        let cursor = BoundDependencySubject::Storage(cursor);

        let effects = OperationEffects::from_storage_plan(
            &bound_unit,
            &builder.finish(),
            &empty_memory_operations(unit),
        );

        let operation = |kind| {
            AnalysisOperation::new(
                AnalysisOperationId::new(unit, 0),
                kind,
                ProgramPointId::from_slot(unit, 0),
                ProgramPointId::from_slot(unit, 1),
            )
        };

        for kind in [AnalysisSuspensionKind::Await, AnalysisSuspensionKind::Yield] {
            let suspended = operation(AnalysisOperationKind::Suspension {
                occurrence: expression.into(),
                kind,
            });

            let completed = operation(AnalysisOperationKind::Call {
                invocation: expression.into(),
                phase: AnalysisCallPhase::Completion,
            });

            let mut state = BTreeSet::from([subject]);

            transfer_operation(&mut state, &suspended, &effects, &effects.universe);

            assert_eq!(
                state,
                BTreeSet::from([subject]),
                "a suspended invocation has not produced its result"
            );

            transfer_operation(&mut state, &completed, &effects, &effects.universe);
            assert!(state.is_empty(), "the result is born only on completion");
        }

        let produced = operation(AnalysisOperationKind::Result {
            expression,
            phase: crate::analysis::model::AnalysisResultPhase::Production,
        });

        let mut pending = BTreeSet::from([subject, cursor]);

        transfer_operation(&mut pending, &produced, &effects, &effects.universe);
        assert_eq!(pending, BTreeSet::from([subject, cursor]), "private production does not publish output storage");

        let published = operation(AnalysisOperationKind::Result {
            expression,
            phase: crate::analysis::model::AnalysisResultPhase::Completion,
        });

        let mut state = BTreeSet::from([subject, cursor]);

        transfer_operation(&mut state, &published, &effects, &effects.universe);

        assert_eq!(
            state,
            BTreeSet::from([cursor]),
            "result publication must not redefine iterator protocol storage"
        );

        let suspended = operation(AnalysisOperationKind::Suspension {
            occurrence: expression.into(),
            kind: AnalysisSuspensionKind::ScopedCall,
        });

        assert!(
            effects.operation_effect(&suspended).is_none(),
            "scoped calls already have separate attempt and completion operations"
        );
    }

    fn test_expression(unit: BoundUnitId) -> (BoundUnit, BoundExpressionId, BoundNodeOrigin) {
        let (unit, expressions) = expression_unit(unit, |tree, origin| {
            vec![push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            )]
        });

        (
            unit,
            expressions[0],
            BoundNodeOrigin::source(callable_key().source()),
        )
    }

    fn empty_memory_operations(unit: BoundUnitId) -> CheckedMemoryOperations {
        CheckedMemoryOperations::try_new(
            unit,
            bray_bound_tree::BoundUnitKind::CallableBody,
            [],
            false,
        )
        .unwrap_or_else(|error| panic!("empty memory operations must build: {error:?}"))
    }
}
