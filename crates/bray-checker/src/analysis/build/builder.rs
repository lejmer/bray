use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundUnitView, SemanticSelection, StoragePlan, StorageScope,
};
use bray_declarations::SyntaxAnchor;

use crate::{CheckerRequestContext, CheckerUnitRoot, CheckerUnitView};

use super::super::assembly::ControlFlowGraphAssembler;
use super::super::id::AnalysisBlockId;
use super::super::model::{
    AnalysisCallPhase, AnalysisEdgeKind, AnalysisExitKind, AnalysisRefinement, AnalysisSuspensionKind, ControlFlowGraph,
};

pub(crate) enum ControlFlowGraphBuildOutcome<E = std::convert::Infallible> {
    Complete(ControlFlowGraph),
    Cancelled,
    UpstreamFailure(E),
}

pub(crate) fn build_control_flow_graph<C>(request: CheckerUnitView<'_, C>) -> ControlFlowGraphBuildOutcome
where
    C: CheckerRequestContext + ?Sized,
{
    build_control_flow_graph_with_storage(request, None, None, None, None, None)
}

pub(crate) fn build_storage_control_flow_graph<C: CheckerRequestContext + ?Sized>(
    cleanup_shapes: &mut crate::asynchronous::CleanupShapeResolver<'_, C>,
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    selections: &bray_bound_tree::CheckedSemanticSelections,
    patterns: Option<&bray_bound_tree::CheckedPatterns>,
    completion_semantics: Option<&bray_bound_tree::CheckedExpressionSemantics>,
) -> ControlFlowGraphBuildOutcome<C::UpstreamError> {
    let cleanup = match crate::asynchronous::graph_cleanup_requirements(cleanup_shapes, request, storage, selections) {
        Ok(cleanup) => cleanup,
        Err(crate::CheckerQueryError::Cancelled) => {
            return ControlFlowGraphBuildOutcome::Cancelled;
        }
        Err(crate::CheckerQueryError::Upstream(error)) => {
            return ControlFlowGraphBuildOutcome::UpstreamFailure(error);
        }
    };

    build_control_flow_graph_with_storage(
        request,
        Some(storage),
        Some(selections),
        Some(cleanup),
        patterns,
        completion_semantics,
    )
}

fn build_control_flow_graph_with_storage<C, E>(
    request: CheckerUnitView<'_, C>,
    checked_storage: Option<&StoragePlan>,
    selections: Option<&bray_bound_tree::CheckedSemanticSelections>,
    cleanup: Option<crate::asynchronous::GraphCleanup>,
    patterns: Option<&bray_bound_tree::CheckedPatterns>,
    completion_semantics: Option<&bray_bound_tree::CheckedExpressionSemantics>,
) -> ControlFlowGraphBuildOutcome<E>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut builder = ControlFlowGraphBuilder::new(request, checked_storage, selections, cleanup);

    builder.patterns = patterns;
    builder.completion_semantics = completion_semantics;

    let entry = builder.push_block();

    let completion = match request.root() {
        CheckerUnitRoot::CallableBody(root) => builder.build_callable_body(root, entry),
        CheckerUnitRoot::Expression(root) => builder.build_expression(root, entry),
        CheckerUnitRoot::ExpressionSequence(root) => builder.build_block(root, entry),
    };

    let Some(completion) = completion else {
        return ControlFlowGraphBuildOutcome::Cancelled;
    };

    if let Some(completion) = completion {
        let exit = match request.root() {
            CheckerUnitRoot::CallableBody(root) => root.into(),
            CheckerUnitRoot::Expression(root) => root.into(),
            CheckerUnitRoot::ExpressionSequence(root) => root.into(),
        };

        builder.push_exit(completion, AnalysisExitKind::NormalFallthrough, exit);
    }

    ControlFlowGraphBuildOutcome::Complete(builder.finish(entry))
}

pub(in crate::analysis) struct ControlFlowGraphBuilder<'view, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) request: CheckerUnitView<'view, C>,
    pub(super) view: BoundUnitView<'view>,
    pub(in crate::analysis) storage: ControlFlowGraphAssembler,
    pub(in crate::analysis) loops: Vec<LoopContext>,
    pub(in crate::analysis) catches: Vec<CatchContext>,
    pub(in crate::analysis) yield_regions: Vec<(SyntaxAnchor, BoundExpressionId)>,
    pub(super) generator_yields: std::collections::BTreeMap<BoundExpressionId, BoundExpressionId>,
    pub(in crate::analysis) result_yields: Vec<ResultYieldContext>,
    pub(in crate::analysis) scopes: Vec<StorageScope>,
    pub(super) checked_storage: Option<&'view StoragePlan>,
    selections: Option<&'view bray_bound_tree::CheckedSemanticSelections>,
    pub(in crate::analysis) cleanup_requirements:
        Option<std::sync::Arc<crate::asynchronous::StorageCleanupRequirements>>,
    pub(super) cleanup_free_operations: std::collections::BTreeSet<BoundExpressionId>,
    /// Constructions whose owner admits cleanup capacity before publication.
    pub(in crate::analysis) admitting_operations: std::collections::BTreeSet<BoundExpressionId>,
    pub(in crate::analysis) scoped_uses: std::collections::BTreeMap<StorageScope, BoundExpressionId>,
    pub(in crate::analysis) patterns: Option<&'view bray_bound_tree::CheckedPatterns>,
    pub(in crate::analysis) completion_semantics: Option<&'view bray_bound_tree::CheckedExpressionSemantics>,
}

#[derive(Clone, Copy)]
pub(in crate::analysis) struct LoopContext {
    pub(in crate::analysis) target: SyntaxAnchor,
    pub(in crate::analysis) continue_target: Option<AnalysisBlockId>,
    pub(in crate::analysis) completion: AnalysisBlockId,
    pub(in crate::analysis) scope_depth: usize,
}

#[derive(Clone, Copy)]
pub(in crate::analysis) struct CatchContext {
    pub(in crate::analysis) expression: BoundExpressionId,
    pub(in crate::analysis) target: AnalysisBlockId,
    pub(in crate::analysis) scope_depth: usize,
}

#[derive(Clone, Copy)]
pub(in crate::analysis) struct ResultYieldContext {
    pub(in crate::analysis) target: SyntaxAnchor,
    pub(in crate::analysis) completion: AnalysisBlockId,
    pub(in crate::analysis) scope_depth: usize,
    pub(in crate::analysis) destination: Option<bray_bound_tree::StorageIdentityId>,
}

impl<'view, C> ControlFlowGraphBuilder<'view, C>
where
    C: CheckerRequestContext + ?Sized,
{
    fn new(
        request: CheckerUnitView<'view, C>,
        checked_storage: Option<&'view StoragePlan>,
        selections: Option<&'view bray_bound_tree::CheckedSemanticSelections>,
        cleanup: Option<crate::asynchronous::GraphCleanup>,
    ) -> Self {
        let (cleanup_requirements, cleanup_free_operations, admitting_operations) = match cleanup {
            Some(cleanup) => (
                Some(cleanup.requirements),
                cleanup.cleanup_free_operations,
                cleanup.admitting_operations,
            ),
            None => Default::default(),
        };

        let scoped_uses: std::collections::BTreeMap<_, _> = selections
            .into_iter()
            .flat_map(|selections| selections.entries())
            .filter_map(|entry| match entry.selection() {
                SemanticSelection::ScopedUse(scoped) => {
                    let Some(BoundExpression::Structured(expression)) = request.view().expression(scoped.expression())
                    else {
                        panic!("selected scoped use retains its structured expression");
                    };

                    let [body] = expression.blocks() else {
                        panic!("selected scoped use retains its sole body");
                    };

                    // A recovered occurrence runs its protocol calls as recovery, like iteration.
                    // Storage planning resolves none of its lifecycle results.
                    (!expression.is_recovered()).then_some((StorageScope::Block(*body), scoped.expression()))
                }
                _ => None,
            })
            .collect();

        Self {
            request,
            view: request.view(),
            storage: ControlFlowGraphAssembler::new(request.view().unit()),
            loops: Vec::new(),
            catches: Vec::new(),
            yield_regions: Vec::new(),
            result_yields: Vec::new(),
            scopes: Vec::new(),
            checked_storage,
            selections,
            cleanup_requirements,
            cleanup_free_operations,
            admitting_operations,
            scoped_uses,
            generator_yields: Default::default(),
            patterns: None,
            completion_semantics: None,
        }
    }

    pub(in crate::analysis) fn push_block(&mut self) -> AnalysisBlockId {
        self.storage.push_block()
    }

    pub(in crate::analysis) fn push_bound(&mut self, block: AnalysisBlockId, node: AnyBoundNodeId) {
        match self.view.node_is_recovered(node) {
            Some(false)
                if matches!(node, AnyBoundNodeId::Expression(expression)
                if self.view.expression(expression).is_some_and(BoundExpression::has_result_region)) => {}
            Some(false) => self.storage.push_bound(block, node),
            Some(true) | None => self.storage.push_recovery(block, node),
        }
    }

    pub(in crate::analysis) fn push_call(
        &mut self,
        block: AnalysisBlockId,
        invocation: bray_bound_tree::BoundExecutionSite,
        phase: AnalysisCallPhase,
    ) {
        let expression = invocation
            .expression()
            .expect("selected invocation retains its actual expression owner");

        match self.view.node_is_recovered(expression.into()) {
            Some(false) => self.storage.push_call(block, invocation, phase),
            Some(true) | None => self.storage.push_recovery(block, expression.into()),
        }
    }

    pub(in crate::analysis) fn push_recovery(&mut self, block: AnalysisBlockId, node: AnyBoundNodeId) {
        self.storage.push_recovery(block, node);
    }

    pub(in crate::analysis) fn push_suspension(
        &mut self,
        block: AnalysisBlockId,
        occurrence: bray_bound_tree::BoundExecutionSite,
        kind: AnalysisSuspensionKind,
    ) {
        match self.view.node_is_recovered(occurrence.node()) {
            Some(false) => self.storage.push_suspension(block, occurrence, kind),
            Some(true) | None => self.storage.push_recovery(block, occurrence.node()),
        }
    }

    pub(in crate::analysis) fn push_edge(
        &mut self,
        source: AnalysisBlockId,
        target: AnalysisBlockId,
        kind: AnalysisEdgeKind,
        refinement: Option<AnalysisRefinement>,
    ) {
        self.storage.push_edge(source, target, kind, refinement);
    }

    pub(in crate::analysis) const fn scope_depth(&self) -> usize {
        self.scopes.len()
    }

    pub(in crate::analysis) const fn request(&self) -> CheckerUnitView<'_, C> {
        self.request
    }

    pub(in crate::analysis) const fn view(&self) -> BoundUnitView<'_> {
        self.view
    }

    pub(in crate::analysis) const fn checked_storage(&self) -> Option<&StoragePlan> {
        self.checked_storage
    }

    pub(in crate::analysis) const fn selections(&self) -> Option<&'view bray_bound_tree::CheckedSemanticSelections> {
        self.selections
    }

    pub(super) fn cancelled(&self) -> bool {
        self.request.is_cancelled()
    }

    fn finish(self, entry: AnalysisBlockId) -> ControlFlowGraph {
        self.storage
            .finish(entry)
            .with_scoped_uses(self.scoped_uses)
            .with_generator_yields(self.generator_yields)
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        AnyBoundNodeId, BoundAwaitExpression, BoundBinaryExpression, BoundBlockExpression, BoundBlockItem,
        BoundCallExpression, BoundCallResult, BoundCallableBody, BoundCallableTarget, BoundControlTransferExpression,
        BoundControlTransferKind, BoundErrorExpression, BoundExpression, BoundExpressionId, BoundForExpression,
        BoundFutureConstruction, BoundMatchArm, BoundMatchExpression, BoundNameExpression, BoundNodeOrigin,
        BoundOperator, BoundPattern, BoundPatternKind, BoundPatternMode, BoundReferenceTarget, BoundResolvedCall,
        BoundStructuredExpression, BoundStructuredExpressionKind, BoundTree, BoundTreeBuilder, BoundUnitId,
        BoundUnitKey, CheckedExpressionTypes, CheckedSemanticSelections, ConversionTarget, SelectedConversion,
        SelectedPropagation, SelectedPropagationBoundary, SemanticSelection, SemanticSelectionEntry,
        StoragePlanBuilder,
    };
    use bray_compiler_known::{ImplementationHook, RepresentationRole};
    use bray_symbols::{
        CallableDefinitionId, CallableInstanceData, GenericArgument, GenericOwnerId, GenericParameterSymbolId,
        GenericSubstitutionData, NamedTypeSymbolId, SemanticValueStore, TypeCallableMemberSymbolId, TypeData, TypeId,
        UnionSymbolId,
    };

    use super::{ControlFlowGraphBuildOutcome, build_control_flow_graph, build_storage_control_flow_graph};
    use crate::CheckerUnitView;
    use crate::analysis::model::ControlFlowGraph;
    use crate::analysis::model::{
        AnalysisEdgeKind, AnalysisExitKind, AnalysisOperationKind, AnalysisResultPhase, AnalysisScopeExitPhase,
        AnalysisSuspensionKind,
    };
    use crate::test_support::{
        TestCheckerContext, available_compiler_known_symbols, callable_entry, callable_key, callable_unit, error_type,
        push_block as push_bound_block, push_callable, push_expression, recovered_tree, semantic_values,
    };

    #[test]
    fn recovered_nodes_produce_typed_recovery_operations_edges_and_exits() {
        let key = callable_key();
        let unit = BoundUnitId::new(6);

        let (tree, root) = recovered_tree(unit, &key);

        let unit = callable_unit(&key, tree, root);
        let entry = callable_entry(&key);
        let context = TestCheckerContext::new(false);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let ControlFlowGraphBuildOutcome::Complete(graph) = build_control_flow_graph(request) else {
            panic!("recovered graph construction must complete");
        };

        assert!(graph.is_well_formed());

        assert!(graph.operations().iter().any(|operation| matches!(
            operation.kind(),
            AnalysisOperationKind::Recovery(node) if node == root.into()
        )));

        assert!(graph.edges().iter().any(|edge| edge.kind() == AnalysisEdgeKind::Recovery));

        assert!(graph.exits().iter().any(|exit| exit.kind() == AnalysisExitKind::Recovery));
    }

    #[test]
    fn short_circuit_rhs_is_reached_only_through_its_required_branch() {
        let key = callable_key();
        let unit = BoundUnitId::new(7);
        let origin = BoundNodeOrigin::source(key.source());

        let mut builder = BoundTreeBuilder::new(unit);

        let left = push_error_expression(&mut builder, origin);
        let right = push_error_expression(&mut builder, origin);

        let binary = BoundExpression::Binary(BoundBinaryExpression::new(
            origin,
            BoundOperator::LogicalAnd,
            [left, right],
            Some(error_type()),
            false,
        ));

        let binary = push_expression(&mut builder, binary);
        let root = push_callable_root(&mut builder, origin, [binary]);
        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        let right_block = block_containing(&graph, right.into());

        let predecessor_kinds = right_block
            .predecessors()
            .iter()
            .filter_map(|edge| graph.edge(*edge).map(|edge| edge.kind()))
            .collect::<Vec<_>>();

        assert_eq!(predecessor_kinds, [AnalysisEdgeKind::ConditionalTrue]);

        let result_phases = graph
            .operations()
            .iter()
            .filter_map(|operation| {
                let AnalysisOperationKind::Result { expression, phase } = operation.kind() else {
                    return None;
                };

                (expression == binary).then_some(phase)
            })
            .collect::<Vec<_>>();

        assert_eq!(
            result_phases,
            [
                AnalysisResultPhase::Begin,
                AnalysisResultPhase::Production,
                AnalysisResultPhase::Completion,
            ]
        );

        let publication = graph.blocks().iter().find(|block| block.operations().iter().any(|id| {
            graph.operation(*id).is_some_and(|operation| matches!(operation.kind(),
                AnalysisOperationKind::Result { expression, phase: AnalysisResultPhase::Completion } if expression == binary))
        })).expect("the selected Boolean publishes after its paths rejoin");

        assert_eq!(publication.predecessors().len(), 2);

        assert_eq!(
            graph
                .operations()
                .iter()
                .filter(|operation| operation.kind().node() == left.into())
                .count(),
            1
        );

        assert!(!graph.operations().iter().any(|operation| matches!(
            operation.kind(), AnalysisOperationKind::Bound(node) if node == binary.into()
        )));
    }

    #[test]
    fn conditional_yields_rejoin_before_the_following_expression() {
        let key = callable_key();
        let unit = BoundUnitId::new(8);
        let origin = BoundNodeOrigin::source(key.source());

        let mut builder = BoundTreeBuilder::new(unit);

        let condition = push_error_expression(&mut builder, origin);
        let target = Some(origin.source_anchor().syntax());
        let first_value = push_error_expression(&mut builder, origin);

        let first_yield = push_expression(
            &mut builder,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Yield,
                Some(first_value),
                target,
                Some(error_type()),
                false,
            )),
        );

        let second_value = push_error_expression(&mut builder, origin);

        let second_yield = push_expression(
            &mut builder,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Yield,
                Some(second_value),
                target,
                Some(error_type()),
                false,
            )),
        );

        let first = push_block(&mut builder, origin, [first_yield]);
        let second = push_block(&mut builder, origin, [second_yield]);

        let conditional = push_expression(
            &mut builder,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::Conditional,
                [condition],
                [first, second],
                [],
                Some(error_type()),
                false,
            )),
        );

        let following = push_error_expression(&mut builder, origin);
        let root = push_callable_root(&mut builder, origin, [conditional, following]);
        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        let following_block = block_containing(&graph, following.into());

        assert!(!following_block.predecessors().is_empty());

        assert!(!graph.exits().iter().any(|exit| exit.kind() == AnalysisExitKind::Yield));
    }

    #[test]
    fn match_arm_yields_rejoin_before_the_following_expression() {
        let key = callable_key();
        let unit = BoundUnitId::new(18);
        let origin = BoundNodeOrigin::source(key.source());
        let mut builder = BoundTreeBuilder::new(unit);
        let subject = push_error_expression(&mut builder, origin);
        let pattern = push_pattern(&mut builder, origin, BoundPatternMode::MatchObserve);
        let value = push_error_expression(&mut builder, origin);

        let yielded = push_expression(
            &mut builder,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Yield,
                Some(value),
                Some(origin.source_anchor().syntax()),
                Some(error_type()),
                false,
            )),
        );

        let arm = push_block(&mut builder, origin, [yielded]);

        let matched = push_expression(
            &mut builder,
            BoundExpression::Match(BoundMatchExpression::new(
                origin,
                subject,
                [BoundMatchArm::new(pattern, None, arm)],
                Some(error_type()),
                false,
            )),
        );

        let following = push_error_expression(&mut builder, origin);
        let root = push_callable_root(&mut builder, origin, [matched, following]);
        let tree = builder.finish();
        let graph = graph(&tree, &key, root);
        let following_block = block_containing(&graph, following.into());

        assert!(!following_block.predecessors().is_empty());

        assert!(graph.exits().iter().all(|exit| exit.kind() != AnalysisExitKind::Yield));
    }

    #[test]
    fn while_else_and_catch_paths_preserve_spec_evaluation_order() {
        let key = callable_key();
        let unit = BoundUnitId::new(8);
        let origin = BoundNodeOrigin::source(key.source());

        let mut builder = BoundTreeBuilder::new(unit);

        let condition = push_error_expression(&mut builder, origin);
        let body_value = push_error_expression(&mut builder, origin);
        let else_value = push_error_expression(&mut builder, origin);

        let body = push_block(&mut builder, origin, [body_value]);
        let else_body = push_block(&mut builder, origin, [else_value]);

        let while_expression = BoundExpression::Structured(BoundStructuredExpression::new(
            origin,
            BoundStructuredExpressionKind::While,
            [condition],
            [body, else_body],
            [],
            Some(error_type()),
            false,
        ));

        let while_expression = push_expression(&mut builder, while_expression);

        let panic_expression = BoundExpression::Structured(BoundStructuredExpression::new(
            origin,
            BoundStructuredExpressionKind::Panic,
            [],
            [],
            [],
            Some(error_type()),
            false,
        ));

        let panic_expression = push_expression(&mut builder, panic_expression);

        let catch_expression = BoundExpression::Structured(BoundStructuredExpression::new(
            origin,
            BoundStructuredExpressionKind::Catch,
            [panic_expression],
            [],
            [],
            Some(error_type()),
            false,
        ));

        let catch_expression = push_expression(&mut builder, catch_expression);
        let root = push_callable_root(&mut builder, origin, [while_expression, catch_expression]);

        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        let else_block = block_containing(&graph, else_value.into());

        assert!(else_block.predecessors().iter().any(|edge| {
            graph
                .edge(*edge)
                .is_some_and(|edge| edge.kind() == AnalysisEdgeKind::ConditionalFalse)
        }));

        assert!(!graph.exits().iter().any(|exit| exit.kind() == AnalysisExitKind::Panic));

        assert!(graph.edges().iter().any(|edge| edge.kind() == AnalysisEdgeKind::Catch));
    }

    #[test]
    fn preselection_calls_retain_normal_and_panic_paths() {
        let key = callable_key();
        let unit = BoundUnitId::new(19);
        let origin = BoundNodeOrigin::source(key.source());
        let mut builder = BoundTreeBuilder::new(unit);
        let callee = push_error_expression(&mut builder, origin);

        let call = push_expression(
            &mut builder,
            BoundExpression::Call(BoundCallExpression::pending(origin, callee, [], [])),
        );

        let root = push_callable_root(&mut builder, origin, [call]);
        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        for kind in [AnalysisExitKind::NormalFallthrough, AnalysisExitKind::Panic] {
            assert!(graph.exits().iter().any(|exit| exit.kind() == kind));
        }
    }

    #[test]
    fn direct_await_has_suspend_resume_and_current_run_cancellation_paths() {
        let key = callable_key();
        let unit = BoundUnitId::new(10);
        let origin = BoundNodeOrigin::source(key.source());

        let mut builder = BoundTreeBuilder::new(unit);

        let operand = push_error_expression(&mut builder, origin);

        let await_expression = push_expression(
            &mut builder,
            BoundExpression::Await(BoundAwaitExpression::pending(origin, operand, false)),
        );

        let root = push_callable_root(&mut builder, origin, [await_expression]);

        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        for edge in [
            AnalysisEdgeKind::Suspension,
            AnalysisEdgeKind::Resume,
            AnalysisEdgeKind::RunCancellation,
        ] {
            assert!(graph.edges().iter().any(|candidate| candidate.kind() == edge));
        }

        assert!(graph.exits().iter().any(|exit| exit.kind() == AnalysisExitKind::Cancellation));

        assert!(graph.operations().iter().any(|operation| matches!(
            operation.kind(),
            AnalysisOperationKind::Suspension {
                occurrence,
                kind: AnalysisSuspensionKind::Await,
            } if occurrence == await_expression.into()
        )));

        let completion = graph
            .blocks()
            .iter()
            .find(|block| {
                block.operations().iter().any(|id| {
                    matches!(graph.operation(*id).expect("block retains its operation").kind(),
                AnalysisOperationKind::Call { invocation, phase: super::super::super::model::AnalysisCallPhase::Completion }
                    if invocation == await_expression.into())
                })
            })
            .expect("await publishes a normal completion");

        assert!(
            graph.edges().iter().any(|edge| edge.source() == completion.id()
                && edge.kind() == AnalysisEdgeKind::RunCancellation
                && edge.refinement().is_none()),
            "post-completion cancellation retains the produced result instead of applying invocation failure"
        );

        assert!(
            matches!(
                completion
                    .operations()
                    .last()
                    .and_then(|id| graph.operation(*id))
                    .map(|operation| operation.kind()),
                Some(AnalysisOperationKind::Call {
                    phase: super::super::super::model::AnalysisCallPhase::Completion,
                    ..
                })
            ),
            "source continuation cannot consume the completed value before the cancellation edge"
        );

        let suspension = graph
            .operations()
            .iter()
            .find(|operation| {
                matches!(operation.kind(),
            AnalysisOperationKind::Suspension { occurrence, kind: AnalysisSuspensionKind::Await }
                if occurrence == await_expression.into())
            })
            .expect("await has its admission boundary");

        assert_eq!(
            suspension.kind().value_consumption_phase(),
            Some(bray_bound_tree::StorageValueConsumptionPhase::Admission),
            "suspending await transfers the operand before either outcome"
        );
    }

    #[test]
    fn compiler_known_task_calls_use_distinct_callees_and_publish_normal_completions() {
        let key = callable_key();
        let unit = BoundUnitId::new(11);
        let origin = BoundNodeOrigin::source(key.source());

        let mut builder = BoundTreeBuilder::new(unit);

        let start = push_task_call(&mut builder, origin, ImplementationHook::FutureStart);

        let join = push_task_call(&mut builder, origin, ImplementationHook::TaskJoin);
        let cancel = push_task_call(&mut builder, origin, ImplementationHook::TaskCancel);

        let root = push_callable_root(&mut builder, origin, [start, join, cancel]);

        let tree = builder.finish();

        let start_callee = call_callee(&tree, start);
        let join_callee = call_callee(&tree, join);
        let cancel_callee = call_callee(&tree, cancel);

        assert_ne!(start_callee, join_callee);
        assert_ne!(start_callee, cancel_callee);
        assert_ne!(join_callee, cancel_callee);

        let graph = graph(&tree, &key, root);

        let operations = graph
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                AnalysisOperationKind::Call {
                    invocation: bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)),
                    phase: super::AnalysisCallPhase::Completion,
                } if [start, join, cancel].contains(&expression) => Some(expression),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(operations, [start, join, cancel]);
    }

    #[test]
    fn run_result_try_forwards_panic_and_universally_bypasses_catch_for_cancellation() {
        let key = callable_key();
        let unit = BoundUnitId::new(12);
        let origin = BoundNodeOrigin::source(key.source());
        let run_result_type = representation_type(RepresentationRole::RunResult);

        let mut builder = BoundTreeBuilder::new(unit);

        let operand = push_name_expression(&mut builder, origin, run_result_type);

        let propagation = push_expression(
            &mut builder,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::ResultPropagation,
                [operand],
                [],
                [],
                Some(error_type()),
                false,
            )),
        );

        let catching = push_expression(
            &mut builder,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::Catch,
                [propagation],
                [],
                [],
                Some(error_type()),
                false,
            )),
        );

        let root = push_callable_root(&mut builder, origin, [catching]);

        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        for edge in [
            AnalysisEdgeKind::RunResultCompleted,
            AnalysisEdgeKind::RunResultPanicked,
            AnalysisEdgeKind::RunResultCancelled,
            AnalysisEdgeKind::Catch,
        ] {
            assert!(graph.edges().iter().any(|candidate| candidate.kind() == edge));
        }

        assert!(graph.exits().iter().any(|exit| exit.kind() == AnalysisExitKind::Cancellation));

        assert!(!graph.exits().iter().any(|exit| exit.kind() == AnalysisExitKind::Panic));
    }

    #[test]
    fn result_try_keeps_error_propagation_separate_from_run_forwarding() {
        let key = callable_key();
        let unit = BoundUnitId::new(14);
        let origin = BoundNodeOrigin::source(key.source());
        let result_type = representation_type(RepresentationRole::Result);

        let mut builder = BoundTreeBuilder::new(unit);

        let operand = push_name_expression(&mut builder, origin, result_type);

        let propagation = push_expression(
            &mut builder,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::ResultPropagation,
                [operand],
                [],
                [],
                Some(error_type()),
                false,
            )),
        );

        let root = push_callable_root(&mut builder, origin, [propagation]);

        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        for edge in [
            AnalysisEdgeKind::ResultSuccess,
            AnalysisEdgeKind::ResultErrorPropagation,
        ] {
            assert!(graph.edges().iter().any(|candidate| candidate.kind() == edge));
        }

        assert!(!graph.edges().iter().any(|edge| matches!(
            edge.kind(),
            AnalysisEdgeKind::RunResultCompleted
                | AnalysisEdgeKind::RunResultPanicked
                | AnalysisEdgeKind::RunResultCancelled
        )));
    }

    #[test]
    fn unselected_result_propagation_preserves_foreign_operand_type_failure() {
        let key = callable_key();
        let unit = BoundUnitId::new(25);
        let origin = BoundNodeOrigin::source(key.source());

        let foreign_values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("foreign semantic values must initialize: {error:?}"));

        let foreign_type = foreign_values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("foreign operand type must intern: {error:?}"));

        let mut builder = BoundTreeBuilder::new(unit);
        let operand = push_name_expression(&mut builder, origin, foreign_type);

        let propagation = push_expression(
            &mut builder,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::ResultPropagation,
                [operand],
                [],
                [],
                Some(error_type()),
                false,
            )),
        );

        let root = push_callable_root(&mut builder, origin, [propagation]);
        let unit = callable_unit(&key, builder.finish(), root);
        let entry = callable_entry(&key);

        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("request semantic values must initialize: {error:?}"));

        let context = TestCheckerContext::new(false).with_semantic_values(values);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_control_flow_graph(request))).is_err());

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::analysis::check::check_control_flow(request)
            }))
            .is_err()
        );
    }

    #[test]
    fn checked_result_propagation_drives_storage_flow_when_operand_representation_is_recovered() {
        let key = callable_key();
        let unit_id = BoundUnitId::new(24);
        let origin = BoundNodeOrigin::source(key.source());
        let mut builder = BoundTreeBuilder::new(unit_id);
        let operand = push_error_expression(&mut builder, origin);

        let propagation = push_expression(
            &mut builder,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::ResultPropagation,
                [operand],
                [],
                [],
                Some(error_type()),
                true,
            )),
        );

        let inner = push_block(&mut builder, origin, [propagation]);

        let inner_expression = push_expression(
            &mut builder,
            BoundExpression::Block(BoundBlockExpression::new(origin, inner, Some(error_type()), true)),
        );

        let root = push_callable_root(&mut builder, origin, [inner_expression]);
        let unit = callable_unit(&key, builder.finish(), root);
        let types = CheckedExpressionTypes::new(unit.unit(), unit.key().kind(), []);

        let selections = CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(
                propagation,
                SemanticSelection::Propagation(SelectedPropagation::Result {
                    boundary: SelectedPropagationBoundary::Callable,
                    result_type: error_type(),
                    error: (
                        crate::test_support::compiler_known_symbol("ResultVariant1Error"),
                        crate::test_support::compiler_known_symbol("ResultVariant1ErrorError"),
                    ),
                    success: (
                        crate::test_support::compiler_known_symbol("ResultVariant0Ok"),
                        crate::test_support::compiler_known_symbol("ResultVariant0OkValue"),
                    ),
                    error_conversion: SelectedConversion::new(error_type(), error_type(), ConversionTarget::Identity),
                }),
            )],
        )
        .unwrap_or_else(|error| panic!("propagation selection must validate: {error:?}"));

        let storage = StoragePlanBuilder::new(unit.unit(), unit.key().kind()).finish();
        let entry = callable_entry(&key);
        let context = TestCheckerContext::new(false);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let ControlFlowGraphBuildOutcome::Complete(graph) = build_storage_control_flow_graph(
            &mut crate::asynchronous::CleanupShapeResolver::new(request),
            request,
            &storage,
            &selections,
            None,
            None,
        ) else {
            panic!("checked storage graph construction must complete");
        };

        for edge in [
            AnalysisEdgeKind::ResultSuccess,
            AnalysisEdgeKind::ResultErrorPropagation,
        ] {
            assert!(graph.edges().iter().any(|candidate| candidate.kind() == edge));
        }

        assert!(
            graph
                .exits()
                .iter()
                .any(|candidate| candidate.kind() == AnalysisExitKind::ResultErrorPropagation)
        );
    }

    #[test]
    fn lexical_exits_broadcast_task_cancellation_before_generic_lifecycle_resolution() {
        let key = callable_key();
        let unit = BoundUnitId::new(13);
        let origin = BoundNodeOrigin::source(key.source());

        let mut builder = BoundTreeBuilder::new(unit);

        let return_expression = push_expression(
            &mut builder,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Return,
                None,
                None,
                Some(error_type()),
                false,
            )),
        );

        let inner = push_block(&mut builder, origin, [return_expression]);

        let inner_expression = push_expression(
            &mut builder,
            BoundExpression::Block(BoundBlockExpression::new(origin, inner, Some(error_type()), false)),
        );

        let outer = push_block(&mut builder, origin, [inner_expression]);

        let root = match builder.push_callable_body(BoundCallableBody::block(origin, outer)) {
            Ok(root) => root,
            Err(error) => panic!("test callable root must be valid: {error:?}"),
        };

        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        let phases = reachable_scope_exit_phases(&graph);

        assert_eq!(
            phases,
            [
                (inner.into(), AnalysisScopeExitPhase::TaskCancellationBroadcast),
                (outer.into(), AnalysisScopeExitPhase::TaskCancellationBroadcast),
                (inner.into(), AnalysisScopeExitPhase::LifecycleResolution),
                (outer.into(), AnalysisScopeExitPhase::LifecycleResolution),
            ]
        );
    }

    #[test]
    fn for_exhaustion_and_match_guard_failure_use_distinct_paths() {
        let key = callable_key();
        let unit = BoundUnitId::new(9);
        let origin = BoundNodeOrigin::source(key.source());

        let mut builder = BoundTreeBuilder::new(unit);

        let source = push_error_expression(&mut builder, origin);
        let iteration_pattern = push_pattern(&mut builder, origin, BoundPatternMode::Declaration);

        let break_expression = BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
            origin,
            BoundControlTransferKind::Break,
            None,
            None,
            Some(error_type()),
            false,
        ));

        let break_expression = push_expression(&mut builder, break_expression);
        let for_body = push_block(&mut builder, origin, [break_expression]);
        let else_value = push_error_expression(&mut builder, origin);
        let for_else = push_block(&mut builder, origin, [else_value]);

        let for_expression = BoundExpression::For(BoundForExpression::new(
            origin,
            bray_bound_tree::BoundIterationSource::new(source, bray_bound_tree::IterationSourceMode::Shared),
            iteration_pattern,
            for_body,
            Some(for_else),
            Some(error_type()),
            false,
        ));

        let for_expression = push_expression(&mut builder, for_expression);

        let subject = push_error_expression(&mut builder, origin);
        let match_pattern = push_pattern(&mut builder, origin, BoundPatternMode::MatchObserve);
        let guard = push_error_expression(&mut builder, origin);
        let arm_value = push_error_expression(&mut builder, origin);
        let arm_body = push_block(&mut builder, origin, [arm_value]);

        let match_expression = BoundExpression::Match(BoundMatchExpression::new(
            origin,
            subject,
            [BoundMatchArm::new(match_pattern, Some(guard), arm_body)],
            Some(error_type()),
            false,
        ));

        let match_expression = push_expression(&mut builder, match_expression);
        let root = push_callable_root(&mut builder, origin, [for_expression, match_expression]);

        let tree = builder.finish();
        let graph = graph(&tree, &key, root);

        let else_block = block_containing(&graph, else_value.into());

        assert_eq!(else_block.predecessors().len(), 1);

        assert!(else_block.predecessors().iter().all(|edge| {
            graph
                .edge(*edge)
                .is_some_and(|edge| edge.kind() == AnalysisEdgeKind::ConditionalFalse)
        }));

        let arm_block = block_containing(&graph, arm_value.into());

        assert!(arm_block.predecessors().iter().any(|edge| {
            graph
                .edge(*edge)
                .is_some_and(|edge| edge.kind() == AnalysisEdgeKind::ConditionalTrue)
        }));

        let guard_block = block_containing(&graph, guard.into());

        assert!(guard_block.successors().iter().any(|edge| {
            graph
                .edge(*edge)
                .is_some_and(|edge| edge.kind() == AnalysisEdgeKind::ConditionalFalse)
        }));
    }

    fn graph(tree: &BoundTree, key: &BoundUnitKey, root: bray_bound_tree::BoundCallableBodyId) -> ControlFlowGraph {
        let unit = callable_unit(key, tree.clone(), root);
        let entry = callable_entry(key);
        let context = TestCheckerContext::new(false);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let ControlFlowGraphBuildOutcome::Complete(graph) = build_control_flow_graph(request) else {
            panic!("valid graph construction must complete");
        };

        graph
    }

    fn reachable_scope_exit_phases(
        graph: &ControlFlowGraph,
    ) -> Vec<(bray_bound_tree::StorageScope, AnalysisScopeExitPhase)> {
        let mut pending = vec![graph.entry()];
        let mut visited = vec![false; graph.blocks().len()];
        let mut phases = Vec::new();

        while let Some(block) = pending.pop() {
            let Some(index) = block.to_index() else {
                continue;
            };

            if visited.get(index).copied().unwrap_or(true) {
                continue;
            }

            visited[index] = true;

            let Some(block) = graph.block(block) else {
                continue;
            };

            for operation in block.operations() {
                let Some(operation) = graph.operation(*operation) else {
                    continue;
                };

                if let AnalysisOperationKind::ScopeExit { scope: block, phase, .. } = operation.kind() {
                    phases.push((block, phase));
                }
            }

            for edge in block.successors().iter().rev() {
                if let Some(edge) = graph.edge(*edge) {
                    pending.push(edge.target());
                }
            }
        }

        phases
    }

    fn push_task_call(
        builder: &mut BoundTreeBuilder,
        origin: BoundNodeOrigin,
        hook: ImplementationHook,
    ) -> BoundExpressionId {
        let callee = push_name_expression(builder, origin, error_type());

        let definition = available_compiler_known_symbols()
            .implementation_symbols::<TypeCallableMemberSymbolId>(hook)
            .next()
            .unwrap_or_else(|| panic!("{hook:?} must be available to checker tests"));

        let callable = callable_instance(definition);

        let result = match hook {
            ImplementationHook::FutureStart => BoundCallResult::Immediate(error_type()),
            ImplementationHook::TaskJoin | ImplementationHook::TaskCancel => {
                BoundCallResult::LazyFuture(BoundFutureConstruction::new(error_type(), error_type()))
            }
            _ => panic!("test helper accepts only compiler-known task operations"),
        };

        push_expression(
            builder,
            BoundExpression::Call(BoundCallExpression::resolved(
                origin,
                callee,
                [],
                [],
                BoundResolvedCall::new(BoundCallableTarget::Declaration(callable), [], result),
            )),
        )
    }

    fn call_callee(tree: &BoundTree, expression: BoundExpressionId) -> BoundExpressionId {
        let Some(BoundExpression::Call(call)) = tree.expression(expression) else {
            panic!("compiler-known task operation must remain a call");
        };

        call.callee()
    }

    fn callable_instance(definition: TypeCallableMemberSymbolId) -> CallableInstanceData {
        let Some(definition) = CallableDefinitionId::try_new(definition.into()) else {
            panic!("compiler-known task methods must be callable definitions");
        };

        let substitution = empty_substitution(definition.symbol());

        CallableInstanceData::new(definition, substitution)
    }

    fn representation_type(role: RepresentationRole) -> TypeId {
        let Some(definition) = available_compiler_known_symbols().representation_symbol::<UnionSymbolId>(role) else {
            panic!("{role:?} must be available to checker tests");
        };

        let definition = NamedTypeSymbolId::from(definition);
        let substitution = empty_substitution(definition.into_any());

        match semantic_values().intern_type(TypeData::Named { definition, substitution }) {
            Ok(ty) => ty,
            Err(error) => panic!("test representation type must be interned: {error:?}"),
        }
    }

    fn empty_substitution(symbol: bray_symbols::AnySymbolId) -> bray_symbols::GenericSubstitutionId {
        let Some(owner) = GenericOwnerId::try_new(symbol) else {
            panic!("test symbol must support a generic substitution");
        };

        let substitution = GenericSubstitutionData::try_new(
            owner,
            std::iter::empty::<GenericParameterSymbolId>(),
            std::iter::empty::<GenericArgument>(),
        );

        let substitution = match substitution {
            Ok(substitution) => substitution,
            Err(error) => panic!("empty test substitution must be valid: {error:?}"),
        };

        match semantic_values().intern_generic_substitution(substitution) {
            Ok(substitution) => substitution,
            Err(error) => panic!("empty test substitution must be interned: {error:?}"),
        }
    }

    fn push_name_expression(builder: &mut BoundTreeBuilder, origin: BoundNodeOrigin, ty: TypeId) -> BoundExpressionId {
        let target = available_compiler_known_symbols()
            .representation_symbol::<UnionSymbolId>(RepresentationRole::RunResult)
            .map(Into::into)
            .unwrap_or_else(|| panic!("RunResult must be available to checker tests"));

        push_expression(
            builder,
            BoundExpression::Name(BoundNameExpression::new(
                origin,
                BoundReferenceTarget::Surface(target),
                Some(ty),
                false,
                bray_symbols::NameAccess::Local,
            )),
        )
    }

    fn push_error_expression(builder: &mut BoundTreeBuilder, origin: BoundNodeOrigin) -> BoundExpressionId {
        push_expression(builder, BoundExpression::Error(BoundErrorExpression::new(origin, error_type())))
    }

    fn push_pattern(
        builder: &mut BoundTreeBuilder,
        origin: BoundNodeOrigin,
        mode: BoundPatternMode,
    ) -> bray_bound_tree::BoundPatternId {
        let pattern = BoundPattern::new(origin, error_type(), mode, BoundPatternKind::Discard, [], []);

        match builder.push_pattern(pattern) {
            Ok(pattern) => pattern,
            Err(error) => panic!("test pattern must be valid: {error:?}"),
        }
    }

    fn push_block(
        builder: &mut BoundTreeBuilder,
        origin: BoundNodeOrigin,
        expressions: impl IntoIterator<Item = BoundExpressionId>,
    ) -> bray_bound_tree::BoundBlockId {
        let items = expressions.into_iter().map(BoundBlockItem::Expression);

        push_bound_block(builder, origin, items)
    }

    fn push_callable_root(
        builder: &mut BoundTreeBuilder,
        origin: BoundNodeOrigin,
        expressions: impl IntoIterator<Item = BoundExpressionId>,
    ) -> bray_bound_tree::BoundCallableBodyId {
        let block = push_block(builder, origin, expressions);

        push_callable(builder, origin, block)
    }

    fn block_containing(graph: &ControlFlowGraph, node: AnyBoundNodeId) -> &crate::analysis::model::AnalysisBlock {
        let Some(block) = graph.blocks().iter().find(|block| {
            block.operations().iter().any(|operation| {
                graph
                    .operation(*operation)
                    .is_some_and(|operation| operation.kind().node() == node)
            })
        }) else {
            panic!("test graph must retain the requested bound node");
        };

        block
    }
}
