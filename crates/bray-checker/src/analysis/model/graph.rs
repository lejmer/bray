use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId, BoundUnitId};

use super::super::id::{AnalysisBlockId, AnalysisEdgeId, AnalysisOperationId};

use super::edge::{AnalysisCaughtResult, AnalysisEdge, AnalysisEdgeKind, AnalysisRefinement};
use super::operation::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind, AnalysisScopeExitPhase};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AnalysisBlock {
    id: AnalysisBlockId,
    operations: Box<[AnalysisOperationId]>,
    predecessors: Box<[AnalysisEdgeId]>,
    successors: Box<[AnalysisEdgeId]>,
    report_boundary: Option<BoundExpressionId>,
}

impl AnalysisBlock {
    pub(crate) fn new(
        id: AnalysisBlockId,
        operations: impl Into<Box<[AnalysisOperationId]>>,
        predecessors: impl Into<Box<[AnalysisEdgeId]>>,
        successors: impl Into<Box<[AnalysisEdgeId]>>,
    ) -> Self {
        Self {
            id,
            operations: operations.into(),
            predecessors: predecessors.into(),
            successors: successors.into(),
            report_boundary: None,
        }
    }

    pub(crate) fn with_report_boundary(mut self, boundary: Option<BoundExpressionId>) -> Self {
        self.report_boundary = boundary;

        self
    }

    pub(crate) const fn report_boundary(&self) -> Option<BoundExpressionId> {
        self.report_boundary
    }

    pub(crate) const fn id(&self) -> AnalysisBlockId {
        self.id
    }

    pub(crate) fn operations(&self) -> &[AnalysisOperationId] {
        &self.operations
    }

    pub(crate) fn predecessors(&self) -> &[AnalysisEdgeId] {
        &self.predecessors
    }

    pub(crate) fn successors(&self) -> &[AnalysisEdgeId] {
        &self.successors
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisExitKind {
    NormalFallthrough,
    Return,
    ResultErrorPropagation,
    Divergence,
    Panic,
    Cancellation,
    Yield,
    Recovery,
}

impl AnalysisExitKind {
    pub(crate) const fn failure_kind(self) -> Option<bray_symbols::DependencyFailureKind> {
        match self {
            Self::Panic => Some(bray_symbols::DependencyFailureKind::Panic),
            Self::Cancellation => Some(bray_symbols::DependencyFailureKind::Cancellation),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AnalysisExit {
    block: AnalysisBlockId,
    kind: AnalysisExitKind,
    node: AnyBoundNodeId,
}

impl AnalysisExit {
    pub(crate) const fn new(block: AnalysisBlockId, kind: AnalysisExitKind, node: AnyBoundNodeId) -> Self {
        Self { block, kind, node }
    }

    pub(crate) const fn node(self) -> AnyBoundNodeId {
        self.node
    }

    pub(crate) const fn block(self) -> AnalysisBlockId {
        self.block
    }

    pub(crate) const fn kind(self) -> AnalysisExitKind {
        self.kind
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ControlFlowGraph {
    unit: BoundUnitId,
    entry: AnalysisBlockId,
    blocks: Box<[AnalysisBlock]>,
    edges: Box<[AnalysisEdge]>,
    operations: Box<[AnalysisOperation]>,
    exits: Box<[AnalysisExit]>,
    component_order: Box<[usize]>,
    report_parents: std::collections::BTreeMap<BoundExpressionId, Option<BoundExpressionId>>,
    loop_expressions: std::collections::BTreeMap<AnalysisBlockId, BoundExpressionId>,
    scoped_uses: std::collections::BTreeMap<bray_bound_tree::StorageScope, BoundExpressionId>,
    generator_yields: std::collections::BTreeMap<BoundExpressionId, BoundExpressionId>,
}

impl ControlFlowGraph {
    pub(crate) fn loop_expression(&self, header: AnalysisBlockId) -> Option<BoundExpressionId> {
        self.loop_expressions.get(&header).copied()
    }

    pub(crate) fn select_cleanup_suspensions(
        &mut self,
        scopes: &std::collections::BTreeSet<bray_bound_tree::StorageScope>,
        replacements: &std::collections::BTreeSet<BoundExpressionId>,
        inputs: &std::collections::BTreeMap<
            BoundExpressionId,
            std::collections::BTreeSet<bray_bound_tree::BodyBehaviorCall>,
        >,
        abandoned_suspends: impl Fn(bray_bound_tree::StorageIdentityId) -> bool,
    ) {
        for operation in &mut self.operations {
            operation.cleanup_suspension = match operation.kind {
                AnalysisOperationKind::ScopeExit {
                    scope: bray_bound_tree::StorageScope::AbandonedTransfer { value, .. },
                    phase: AnalysisScopeExitPhase::LifecycleResolution,
                    ..
                } => abandoned_suspends(value),
                AnalysisOperationKind::ScopeExit {
                    scope,
                    phase: AnalysisScopeExitPhase::LifecycleResolution,
                    ..
                } => scopes.contains(&scope),
                AnalysisOperationKind::Bound(AnyBoundNodeId::Expression(expression)) => {
                    replacements.contains(&expression) || inputs.contains_key(&expression)
                }
                AnalysisOperationKind::Call { invocation, phase: AnalysisCallPhase::Attempt } => invocation
                    .expression()
                    .is_some_and(|expression| inputs.contains_key(&expression)),
                AnalysisOperationKind::AssignmentInstall(expression) => replacements.contains(&expression),
                _ => false,
            };
        }
    }

    pub(crate) fn new(
        unit: BoundUnitId,
        entry: AnalysisBlockId,
        blocks: impl Into<Box<[AnalysisBlock]>>,
        edges: impl Into<Box<[AnalysisEdge]>>,
        operations: impl Into<Box<[AnalysisOperation]>>,
        exits: impl Into<Box<[AnalysisExit]>>,
        loop_expressions: std::collections::BTreeMap<AnalysisBlockId, BoundExpressionId>,
    ) -> Self {
        let mut graph = Self {
            unit,
            entry,
            blocks: blocks.into(),
            edges: edges.into(),
            operations: operations.into(),
            exits: exits.into(),
            component_order: Box::new([]),
            report_parents: std::collections::BTreeMap::new(),
            loop_expressions,
            scoped_uses: std::collections::BTreeMap::new(),
            generator_yields: std::collections::BTreeMap::new(),
        };

        assert!(
            graph.is_well_formed(),
            "control-flow graph construction violated its invariants for {unit:?}"
        );

        let components = bray_base::strongly_connected_components(graph.blocks.iter().map(|block| block.id()), |id| {
            graph
                .block(id)
                .expect("graph member exists")
                .successors()
                .iter()
                .map(|edge| graph.edge(*edge).expect("successor exists").target())
                .collect::<Vec<_>>()
        });

        let mut order = vec![0; graph.blocks.len()];

        for (rank, component) in components.into_iter().enumerate() {
            let cyclic = component.len() > 1
                || component.iter().any(|block| {
                    graph
                        .block(*block)
                        .expect("graph member exists")
                        .successors()
                        .iter()
                        .any(|edge| graph.edge(*edge).expect("successor exists").target() == *block)
                });

            // The execution flow's joins take a new path name at every join that is not a loop
            // header. They converge only because every cycle passes a loop header.
            assert!(
                !cyclic || component.iter().any(|block| graph.is_loop_header(*block)),
                "cyclic component {component:?} of {unit:?} has no loop header"
            );

            for block in component {
                order[block.to_index().expect("component block has an index")] = rank;
            }
        }

        graph.component_order = order.into();

        graph
    }

    pub(in crate::analysis) fn with_report_parents(
        mut self,
        parents: std::collections::BTreeMap<BoundExpressionId, Option<BoundExpressionId>>,
    ) -> Self {
        self.report_parents = parents;

        self
    }

    pub(crate) fn report_parent(&self, boundary: BoundExpressionId) -> Option<BoundExpressionId> {
        self.report_parents[&boundary]
    }

    pub(in crate::analysis) fn with_scoped_uses(
        mut self,
        scoped_uses: std::collections::BTreeMap<bray_bound_tree::StorageScope, BoundExpressionId>,
    ) -> Self {
        self.scoped_uses = scoped_uses;

        self
    }

    pub(crate) const fn scoped_uses(
        &self,
    ) -> &std::collections::BTreeMap<bray_bound_tree::StorageScope, BoundExpressionId> {
        &self.scoped_uses
    }

    pub(in crate::analysis) fn with_generator_yields(
        mut self,
        yields: std::collections::BTreeMap<BoundExpressionId, BoundExpressionId>,
    ) -> Self {
        self.generator_yields = yields;

        self
    }

    pub(crate) fn generator_yield(&self, expression: BoundExpressionId) -> Option<BoundExpressionId> {
        self.generator_yields.get(&expression).copied()
    }

    pub(crate) fn generator_yields(&self) -> impl Iterator<Item = (BoundExpressionId, BoundExpressionId)> + '_ {
        self.generator_yields.iter().map(|(&element, &generator)| (element, generator))
    }

    pub(crate) fn exited_report_boundaries(&self, edge: &AnalysisEdge) -> impl Iterator<Item = BoundExpressionId> + '_ {
        let source = self
            .block(edge.source())
            .expect("report source belongs to its graph")
            .report_boundary();

        let target = self
            .block(edge.target())
            .expect("report destination belongs to its graph")
            .report_boundary();

        std::iter::successors(source, |boundary| self.report_parent(*boundary)).take_while(move |boundary| {
            !std::iter::successors(target, |parent| self.report_parent(*parent)).any(|parent| parent == *boundary)
        })
    }

    /// Components precede every successor outside their own cycle.
    pub(crate) fn component_order(&self, block: AnalysisBlockId) -> usize {
        self.component_order[block.to_index().expect("graph block has an index")]
    }

    pub(in crate::analysis) fn has_cyclic_input(&self, block: &AnalysisBlock) -> bool {
        let rank = self.component_order(block.id());

        block.predecessors().iter().any(|edge| {
            let predecessor = self.edge(*edge).expect("block predecessor belongs to its graph").source();

            self.component_order(predecessor) == rank
        })
    }

    pub(in crate::analysis) fn is_loop_header(&self, block: AnalysisBlockId) -> bool {
        self.block(block)
            .expect("the loop header query retains its graph block")
            .predecessors()
            .iter()
            .any(|edge| {
                matches!(
                    self.edge(*edge).expect("the predecessor belongs to its graph").kind(),
                    AnalysisEdgeKind::LoopBack | AnalysisEdgeKind::LoopContinue
                )
            })
    }

    /// Whether the edge's component follows every other enabled successor.
    pub(in crate::analysis) fn is_last_successor(
        &self,
        source: &AnalysisBlock,
        edge: &AnalysisEdge,
        enabled: impl Fn(AnalysisEdgeId) -> bool,
    ) -> bool {
        let rank = self.component_order(edge.target());

        source.successors().iter().all(|&successor| {
            successor == edge.id()
                || !enabled(successor)
                || self.component_order(self.edge(successor).expect("successor belongs to its graph").target()) < rank
        })
    }

    pub(crate) const fn unit(&self) -> BoundUnitId {
        self.unit
    }

    pub(crate) const fn entry(&self) -> AnalysisBlockId {
        self.entry
    }

    pub(crate) fn blocks(&self) -> &[AnalysisBlock] {
        &self.blocks
    }

    pub(crate) fn edges(&self) -> &[AnalysisEdge] {
        &self.edges
    }

    pub(crate) fn operations(&self) -> &[AnalysisOperation] {
        &self.operations
    }

    pub(crate) fn exits(&self) -> &[AnalysisExit] {
        &self.exits
    }

    /// Exits that publish a normal result, including the error variant of a Result.
    pub(crate) fn completion_exits(&self) -> impl Iterator<Item = &AnalysisExit> {
        self.exits.iter().filter(|exit| {
            matches!(
                exit.kind(),
                AnalysisExitKind::Return
                    | AnalysisExitKind::NormalFallthrough
                    | AnalysisExitKind::ResultErrorPropagation
            )
        })
    }

    /// Exits that transfer the run's panic or cancellation outcome.
    pub(crate) fn abnormal_exits(&self) -> impl Iterator<Item = &AnalysisExit> {
        self.exits.iter().filter(|exit| exit.kind().failure_kind().is_some())
    }

    pub(crate) fn block(&self, id: AnalysisBlockId) -> Option<&AnalysisBlock> {
        (id.unit() == self.unit)
            .then(|| id.to_index())
            .flatten()
            .and_then(|index| self.blocks.get(index))
    }

    pub(crate) fn edge(&self, id: AnalysisEdgeId) -> Option<&AnalysisEdge> {
        (id.unit() == self.unit)
            .then(|| id.to_index())
            .flatten()
            .and_then(|index| self.edges.get(index))
    }

    pub(crate) fn operation(&self, id: AnalysisOperationId) -> Option<&AnalysisOperation> {
        (id.unit() == self.unit)
            .then(|| id.to_index())
            .flatten()
            .and_then(|index| self.operations.get(index))
    }

    pub(crate) fn is_well_formed(&self) -> bool {
        if self.entry.unit() != self.unit() || self.block(self.entry).is_none() {
            return false;
        }

        let blocks_are_valid = self.blocks.iter().all(|block| {
            block.id().unit() == self.unit
                && block.operations().iter().all(|operation| {
                    operation.unit() == self.unit
                        && self.operation(*operation).is_some_and(|record| record.id() == *operation)
                })
        });

        let operations_are_valid = self.operations().iter().all(|operation| {
            operation.id().unit() == self.unit
                && operation.before().unit() == self.unit
                && operation.after().unit() == self.unit
                && operation.before().to_index().is_some()
                && operation.after().to_index().is_some()
                && operation.kind().node().unit() == self.unit
        });

        let edges_are_valid = self.edges().iter().all(|edge| {
            edge.id().unit() == self.unit
                && self.block(edge.source()).is_some()
                && self.block(edge.target()).is_some()
                && (edge.source() != edge.target() || edge.kind() == AnalysisEdgeKind::LoopBack)
                && (!matches!(edge.kind(), AnalysisEdgeKind::LoopBack | AnalysisEdgeKind::LoopContinue)
                    || self.loop_expression(edge.target()).is_some())
        });

        let refinements_are_valid = self.edges().iter().all(|edge| match edge.refinement() {
            Some(
                AnalysisRefinement::InvocationFailure(invocation, _)
                | AnalysisRefinement::InvocationEntry { invocation, .. }
                | AnalysisRefinement::InvocationBackingFailure(invocation)
                | AnalysisRefinement::CleanupAdmissionFailure(invocation)
                | AnalysisRefinement::InvocationCompletion(invocation)
                | AnalysisRefinement::InvocationPresence(invocation, _)
                | AnalysisRefinement::InvocationVariant(invocation, _)
                | AnalysisRefinement::InvocationBoolean(invocation, _),
            ) => invocation.node().unit() == self.unit,
            Some(AnalysisRefinement::CleanupOutcome { scope, exit, .. }) => {
                scope.unit() == self.unit && exit.unit() == self.unit
            }
            Some(AnalysisRefinement::BeginCleanup(_)) => true,
            Some(AnalysisRefinement::CaughtResult { expression, outcome }) => {
                expression.unit() == self.unit
                    && match outcome {
                        AnalysisCaughtResult::Completed(Some(operand)) => operand.unit() == self.unit,
                        _ => true,
                    }
            }
            Some(
                AnalysisRefinement::Condition { expression, .. }
                | AnalysisRefinement::PropagationOutcome { expression, .. }
                | AnalysisRefinement::GeneratorStorageFailure(expression)
                | AnalysisRefinement::TrustBoundary(expression),
            ) => expression.unit() == self.unit,
            Some(AnalysisRefinement::PatternOutcome { subject, pattern, .. }) => {
                subject.unit() == self.unit && pattern.unit() == self.unit
            }
            None => true,
        });

        let loops_are_valid = self
            .loop_expressions
            .iter()
            .all(|(header, expression)| self.block(*header).is_some() && expression.unit() == self.unit);

        let exits_are_valid = self
            .exits
            .iter()
            .all(|exit| exit.node().unit() == self.unit && self.block(exit.block()).is_some());

        blocks_are_valid
            && operations_are_valid
            && edges_are_valid
            && refinements_are_valid
            && loops_are_valid
            && exits_are_valid
    }
}
