use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId, BoundPatternId, BoundUnitId};
use bray_compiler_known::ImplementationHook;

use super::id::{AnalysisBlockId, AnalysisEdgeId, AnalysisOperationId, ProgramPointId};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisOperationKind {
    Bound(AnyBoundNodeId),
    AssignmentInstall(BoundExpressionId),
    PatternObservation(BoundPatternId),
    Result {
        expression: BoundExpressionId,
        phase: AnalysisResultPhase,
    },
    ScopedResult(ScopedResultTransfer),
    Call {
        invocation: bray_bound_tree::BoundExecutionSite,
        phase: AnalysisCallPhase,
    },
    Suspension {
        occurrence: bray_bound_tree::BoundExecutionSite,
        kind: AnalysisSuspensionKind,
    },
    ScopeExit {
        scope: bray_bound_tree::StorageScope,
        exit: AnyBoundNodeId,
        phase: AnalysisScopeExitPhase,
        preserves_exit_value: bool,
    },
    Recovery(AnyBoundNodeId),
}

impl AnalysisOperationKind {
    pub(crate) fn awaited_expression(self) -> Option<BoundExpressionId> {
        match self {
            Self::Suspension { occurrence, kind: AnalysisSuspensionKind::Await } => occurrence.expression(),
            _ => None,
        }
    }

    /// Returns the explicit operation that can consume an evaluated memory operand.
    pub(crate) const fn explicit_attempt_expression(self) -> Option<BoundExpressionId> {
        match self {
            Self::Bound(AnyBoundNodeId::Expression(expression))
            | Self::Call {
                invocation: bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)),
                phase: AnalysisCallPhase::Attempt,
            } => Some(expression),
            _ => None,
        }
    }

    /// Selects physical accesses at their checked phase. Output definitions are
    /// successful publications, never reads that consume their own result slot.
    pub(crate) fn storage_plans(
        self,
        storage: &bray_bound_tree::StoragePlan,
    ) -> impl Iterator<Item = bray_bound_tree::StorageAccessPlan> + '_ {
        use bray_bound_tree::{StorageAccessPlanRole as Role, StorageAccessPurpose as Purpose};

        storage.occurrence_plans(self.occurrence()).filter(move |plan| {
            let role = storage.access_plan_role(*plan);

            if role == Role::OutputDefinition {
                return false;
            }

            let produced = storage.access_is_produced_at(plan.access(), self.occurrence());
            let replacement = matches!(plan.purpose(), Purpose::Assignment | Purpose::Write);

            match self {
                Self::AssignmentInstall(_) => replacement,
                Self::Call { phase: AnalysisCallPhase::Input, .. } => {
                    matches!(plan.purpose(), Purpose::Borrow(_)) && !produced
                }
                Self::Call { phase: AnalysisCallPhase::Attempt, .. } => {
                    !produced && !replacement && !matches!(plan.purpose(), Purpose::Borrow(_) | Purpose::Initialize)
                }
                Self::Call { phase: AnalysisCallPhase::Completion, .. } => {
                    !replacement
                        && (produced
                            || role == Role::PrivateInputInitialization
                            || role == Role::Observation && !matches!(plan.purpose(), Purpose::Borrow(_)))
                }
                Self::Bound(_) | Self::Recovery(_) => role != Role::PrivateInputInitialization,
                Self::Result { .. } | Self::ScopedResult(_) | Self::PatternObservation(_) | Self::ScopeExit { .. } => {
                    false
                }
                Self::Suspension {
                    kind: AnalysisSuspensionKind::Await | AnalysisSuspensionKind::Yield,
                    ..
                } => !matches!(plan.purpose(), Purpose::Borrow(_) | Purpose::Initialize),
                Self::Suspension { kind: AnalysisSuspensionKind::ScopedCall, .. } => false,
            }
        })
    }

    /// The checked value-transport boundary executed by this operation.
    pub(crate) const fn value_consumption_phase(self) -> Option<bray_bound_tree::StorageValueConsumptionPhase> {
        use bray_bound_tree::StorageValueConsumptionPhase;

        match self {
            Self::Call { phase: AnalysisCallPhase::Attempt, .. }
            | Self::Suspension { kind: AnalysisSuspensionKind::Await, .. } => {
                Some(StorageValueConsumptionPhase::Admission)
            }
            Self::Bound(_)
            | Self::AssignmentInstall(_)
            | Self::Call { phase: AnalysisCallPhase::Completion, .. }
            | Self::Result { phase: AnalysisResultPhase::Completion, .. } => {
                Some(StorageValueConsumptionPhase::Completion)
            }
            Self::Call { phase: AnalysisCallPhase::Input, .. }
            | Self::Result {
                phase: AnalysisResultPhase::Begin | AnalysisResultPhase::Production,
                ..
            }
            | Self::ScopedResult(_)
            | Self::PatternObservation(_)
            | Self::Suspension {
                kind: AnalysisSuspensionKind::Yield | AnalysisSuspensionKind::ScopedCall,
                ..
            }
            | Self::ScopeExit { .. }
            | Self::Recovery(_) => None,
        }
    }

    pub(crate) const fn is_normal_cleanup(self) -> bool {
        matches!(
            self,
            Self::ScopeExit { preserves_exit_value: true, .. }
                | Self::Bound(AnyBoundNodeId::Expression(_))
                | Self::AssignmentInstall(_)
                | Self::Result { phase: AnalysisResultPhase::Completion, .. }
                | Self::Call {
                    invocation: bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(_)),
                    phase: AnalysisCallPhase::Completion,
                }
        )
    }

    pub(crate) const fn occurrence(self) -> bray_bound_tree::BoundExecutionSite {
        match self {
            Self::Call { invocation, .. } => invocation,
            Self::ScopedResult(transfer) => transfer.invocation,
            Self::Suspension { occurrence, .. } => occurrence,
            Self::ScopeExit { exit, .. } => bray_bound_tree::BoundExecutionSite::Cleanup(exit),
            _ => bray_bound_tree::BoundExecutionSite::Node(self.node()),
        }
    }

    pub(crate) const fn node(self) -> AnyBoundNodeId {
        match self {
            Self::Bound(node) | Self::Recovery(node) => node,
            Self::PatternObservation(pattern) => AnyBoundNodeId::Pattern(pattern),
            Self::Call { invocation, .. } => invocation.node(),
            Self::ScopedResult(transfer) => transfer.invocation.node(),
            Self::Suspension { occurrence, .. } => occurrence.node(),
            Self::Result { expression, .. } | Self::AssignmentInstall(expression) => {
                AnyBoundNodeId::Expression(expression)
            }
            Self::ScopeExit { scope, .. } => scope.node(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ScopedResultTransfer {
    pub(crate) invocation: bray_bound_tree::BoundExecutionSite,
    /// The completed protocol slot. Fallthrough produces unit without invoking a call.
    pub(crate) source: Option<bray_bound_tree::StorageIdentityId>,
    pub(crate) projection: bray_bound_tree::StorageProjection,
    pub(crate) destination: ScopedResultDestination,
}

impl ScopedResultTransfer {
    pub(crate) fn selected_variant(self) -> bray_symbols::UnionVariantSymbolId {
        match self.projection {
            bray_bound_tree::StorageProjection::ActiveUnionPayloadField { variant, .. } => variant,
            _ => unreachable!("scoped result selects a checked Result payload"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ScopedResultDestination {
    Capability(bray_bound_tree::StorageIdentityId),
    Region {
        slot: bray_bound_tree::StorageIdentityId,
        displaced: Option<bray_bound_tree::StorageIdentityId>,
    },
    Incident {
        pending: bool,
    },
    Discard,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisResultPhase {
    Begin,
    /// Form the selected private value from its evaluated operands.
    Production,
    Completion,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisCallPhase {
    Input,
    Attempt,
    Completion,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisSuspensionKind {
    Await,
    Yield,
    ScopedCall,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisTaskOperationKind {
    /// `Future<T>.start()` immediately transfers the future into an owned task.
    Start,
    /// `Task<T>.join()` transfers the task into a lazy observation computation.
    Join,
    /// `Task<T>.cancel()` transfers the task into a lazy cancellation computation.
    Cancel,
}

impl AnalysisTaskOperationKind {
    pub(crate) const fn from_implementation_hook(hook: ImplementationHook) -> Option<Self> {
        match hook {
            ImplementationHook::FutureStart => Some(Self::Start),
            ImplementationHook::TaskJoin => Some(Self::Join),
            ImplementationHook::TaskCancel => Some(Self::Cancel),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisScopeExitPhase {
    /// Requests cancellation for every recursively owned unresolved task without waiting.
    TaskCancellationBroadcast,
    /// Resolves joining, finalization, destruction, and related lifecycle obligations.
    LifecycleResolution,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AnalysisOperation {
    id: AnalysisOperationId,
    kind: AnalysisOperationKind,
    before: ProgramPointId,
    after: ProgramPointId,
    cleanup_suspension: bool,
    scoped_exit: Option<(bray_bound_tree::StorageExitPoint, bool)>,
}

impl AnalysisOperation {
    pub(crate) const fn new(
        id: AnalysisOperationId,
        kind: AnalysisOperationKind,
        before: ProgramPointId,
        after: ProgramPointId,
    ) -> Self {
        Self {
            id,
            kind,
            before,
            after,
            cleanup_suspension: false,
            scoped_exit: None,
        }
    }

    pub(super) fn with_scoped_exit(
        mut self,
        exit: bray_bound_tree::StorageExitPoint,
        preserves_exit_value: bool,
    ) -> Self {
        self.scoped_exit = Some((exit, preserves_exit_value));

        self
    }

    pub(crate) fn scoped_exit(self) -> Option<bray_bound_tree::StorageExitPoint> {
        self.scoped_exit.map(|(exit, _)| exit)
    }

    pub(crate) fn is_normal_cleanup(self) -> bool {
        self.scoped_exit
            .map_or_else(|| self.kind.is_normal_cleanup(), |(_, normal)| normal)
    }

    pub(crate) fn cleanup_suspension(self) -> Option<bray_bound_tree::BoundExecutionSite> {
        self.cleanup_suspension
            .then(|| bray_bound_tree::BoundExecutionSite::Cleanup(self.kind.occurrence().node()))
    }

    pub(crate) fn suspension(self) -> Option<bray_bound_tree::BoundExecutionSite> {
        match self.kind {
            AnalysisOperationKind::Suspension { occurrence, .. } => Some(occurrence),
            _ => self.cleanup_suspension(),
        }
    }

    pub(crate) const fn id(self) -> AnalysisOperationId {
        self.id
    }

    pub(crate) const fn kind(self) -> AnalysisOperationKind {
        self.kind
    }

    pub(crate) const fn before(self) -> ProgramPointId {
        self.before
    }

    pub(crate) const fn after(self) -> ProgramPointId {
        self.after
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AnalysisEdgeKind {
    Sequential,
    ConditionalTrue,
    ConditionalFalse,
    MatchArm,
    MatchNoMatch,
    LoopEntry,
    LoopBack,
    LoopBreak,
    LoopContinue,
    Return,
    Divergence,
    ResultSuccess,
    ResultErrorPropagation,
    RunResultCompleted,
    RunResultPanicked,
    RunResultCancelled,
    NullablePresent,
    NullableAbsent,
    Catch,
    Panic,
    Suspension,
    Resume,
    /// Cancellation before an asynchronous body begins execution.
    EntryCancellation,
    RunCancellation,
    ScopeExit,
    Yield,
    Recovery,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum AnalysisRefinement {
    Condition {
        expression: BoundExpressionId,
        value: bool,
    },
    PropagationOutcome {
        expression: BoundExpressionId,
        outcome: AnalysisPropagationOutcome,
    },
    CaughtResult {
        expression: BoundExpressionId,
        outcome: AnalysisCaughtResult,
    },
    PatternOutcome {
        subject: BoundExpressionId,
        pattern: BoundPatternId,
        value: bool,
    },
    TrustBoundary(BoundExpressionId),
    InvocationEntry {
        invocation: bray_bound_tree::BoundExecutionSite,
        admitted: bool,
    },
    InvocationBackingFailure(bray_bound_tree::BoundExecutionSite),
    /// Securing cleanup capacity for the invocation's scoped exit fails before entry.
    /// Unlike backing, it fails only when that exit can unwind.
    CleanupAdmissionFailure(bray_bound_tree::BoundExecutionSite),
    InvocationFailure(bray_bound_tree::BoundExecutionSite, bray_symbols::DependencyFailureKind),
    GeneratorStorageFailure(BoundExpressionId),
    InvocationCompletion(bray_bound_tree::BoundExecutionSite),
    InvocationPresence(bray_bound_tree::BoundExecutionSite, bool),
    InvocationBoolean(bray_bound_tree::BoundExecutionSite, bool),
    InvocationVariant(bray_bound_tree::BoundExecutionSite, bray_symbols::UnionVariantSymbolId),
    BeginCleanup(bray_symbols::DependencyFailureKind),
    CleanupOutcome {
        scope: bray_bound_tree::StorageScope,
        exit: AnyBoundNodeId,
        failure: Option<bray_symbols::DependencyFailureKind>,
    },
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum AnalysisCaughtResult {
    Completed(Option<BoundExpressionId>),
    Panicked,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum AnalysisPropagationOutcome {
    Success,
    Failure,
    RunFailure(bray_symbols::DependencyFailureKind),
}

impl AnalysisPropagationOutcome {
    pub(crate) fn variant(
        self,
        selection: &bray_bound_tree::SelectedPropagation,
    ) -> Option<(bray_symbols::UnionVariantSymbolId, bool)> {
        match self {
            Self::Success | Self::Failure => selection.success().map(|(variant, _)| (variant, self == Self::Success)),
            Self::RunFailure(kind) => {
                let bray_bound_tree::SelectedPropagation::CurrentRun { panicked, cancelled, .. } = selection else {
                    panic!("run failure has no checked RunResult selection");
                };

                Some((
                    match kind {
                        bray_symbols::DependencyFailureKind::Panic => panicked.0,
                        bray_symbols::DependencyFailureKind::Cancellation => *cancelled,
                    },
                    true,
                ))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AnalysisEdge {
    id: AnalysisEdgeId,
    source: AnalysisBlockId,
    target: AnalysisBlockId,
    kind: AnalysisEdgeKind,
    refinement: Option<AnalysisRefinement>,
}

impl AnalysisEdge {
    pub(crate) const fn new(
        id: AnalysisEdgeId,
        source: AnalysisBlockId,
        target: AnalysisBlockId,
        kind: AnalysisEdgeKind,
        refinement: Option<AnalysisRefinement>,
    ) -> Self {
        Self { id, source, target, kind, refinement }
    }

    pub(crate) const fn id(self) -> AnalysisEdgeId {
        self.id
    }

    pub(crate) const fn source(self) -> AnalysisBlockId {
        self.source
    }

    pub(crate) const fn target(self) -> AnalysisBlockId {
        self.target
    }

    pub(crate) const fn kind(self) -> AnalysisEdgeKind {
        self.kind
    }

    pub(crate) const fn is_dependency_failure(self) -> bool {
        matches!(
            self.refinement,
            Some(
                AnalysisRefinement::InvocationFailure(..)
                    | AnalysisRefinement::CleanupAdmissionFailure(_)
                    | AnalysisRefinement::CleanupOutcome { failure: Some(_), .. }
            )
        )
    }

    pub(crate) const fn refinement(self) -> Option<AnalysisRefinement> {
        self.refinement
    }

    pub(crate) const fn cleanup_failure_point(self) -> Option<bray_bound_tree::StorageExitPoint> {
        match self.refinement {
            Some(AnalysisRefinement::CleanupOutcome { scope, exit, failure: Some(_) }) => {
                Some(bray_bound_tree::StorageExitPoint::new(scope, exit))
            }
            _ => None,
        }
    }
}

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
            for block in component {
                order[block.to_index().expect("component block has an index")] = rank;
            }
        }

        graph.component_order = order.into();

        graph
    }

    pub(super) fn with_report_parents(
        mut self,
        parents: std::collections::BTreeMap<BoundExpressionId, Option<BoundExpressionId>>,
    ) -> Self {
        self.report_parents = parents;

        self
    }

    pub(crate) fn report_parent(&self, boundary: BoundExpressionId) -> Option<BoundExpressionId> {
        self.report_parents[&boundary]
    }

    pub(super) fn with_scoped_uses(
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

    pub(super) fn with_generator_yields(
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

    pub(super) fn has_cyclic_input(&self, block: &AnalysisBlock) -> bool {
        let rank = self.component_order(block.id());

        block.predecessors().iter().any(|edge| {
            let predecessor = self.edge(*edge).expect("block predecessor belongs to its graph").source();

            self.component_order(predecessor) == rank
        })
    }

    pub(super) fn is_loop_header(&self, block: AnalysisBlockId) -> bool {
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
    pub(super) fn is_last_successor(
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
