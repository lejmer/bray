use std::sync::Arc;

use bray_base::shared_slice;
use bray_symbols::{ConstantTermId, ConstantValueId, StructSymbolId, TypeId, UnionVariantSymbolId};

use crate::{
    MirBlockId, MirCallableReference, MirFrameStateId, MirOperand, MirPlace, MirSourceAnchor,
};

/// Borrowed storage for the enclosing cleanup sequence's state and owned report.
/// Structural cleanup updates this collection without dispatching or shielding it again.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirCleanupCollection {
    pub(crate) state: MirPlace,
    pub(crate) report: MirPlace,
    pub(crate) retention: Option<Arc<crate::MirFrameRetention>>,
}

impl MirCleanupCollection {
    /// Names the collection retained by the caller across this cleanup operation.
    pub const fn new(state: MirPlace, report: MirPlace) -> Self {
        Self {
            state,
            report,
            retention: None,
        }
    }

    /// Preserves checked enclosing state until concrete cleanup is expanded.
    pub fn with_retention(mut self, retention: Option<Arc<crate::MirFrameRetention>>) -> Self {
        self.retention = retention;

        self
    }

    /// Returns the enclosing continuation contract for cleanup that may suspend.
    pub fn retention(&self) -> Option<&Arc<crate::MirFrameRetention>> {
        self.retention.as_ref()
    }

    /// Returns the four-way cleanup state slot.
    pub const fn state(&self) -> &MirPlace {
        &self.state
    }

    /// Returns the report slot, initialized whenever the state is not Normal.
    pub const fn report(&self) -> &MirPlace {
        &self.report
    }

    /// Visits both borrowed storage identities in parameter order.
    pub fn places(&self) -> [&MirPlace; 2] {
        [&self.state, &self.report]
    }
}

/// Trusted inline assembly whose checked labels may leave the ordinary control-flow path.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirInlineAssemblyTerminator {
    contract: bray_bound_tree::InlineAssemblyContract,
    pub(crate) inputs: MirOperand,
    inputs_type: TypeId,
    output_type: TypeId,
    pub(crate) normal: MirBlockId,
    pub(crate) alternates: Arc<[MirBlockId]>,
    symbols: Arc<[MirCallableReference]>,
}

impl MirInlineAssemblyTerminator {
    /// Creates one explicit assembly terminator with normal and alternate successors.
    pub fn new(
        contract: bray_bound_tree::InlineAssemblyContract,
        inputs: MirOperand,
        inputs_type: TypeId,
        output_type: TypeId,
        normal: MirBlockId,
        alternates: impl IntoIterator<Item = MirBlockId>,
        symbols: impl IntoIterator<Item = MirCallableReference>,
    ) -> Self {
        Self {
            contract,
            inputs,
            inputs_type,
            output_type,
            normal,
            alternates: shared_slice(alternates),
            symbols: shared_slice(symbols),
        }
    }

    /// Returns the exactly checked assembly contract.
    pub const fn contract(&self) -> bray_bound_tree::InlineAssemblyContract {
        self.contract
    }

    /// Returns the structural input tuple.
    pub const fn inputs(&self) -> &MirOperand {
        &self.inputs
    }

    /// Returns the structural input tuple type.
    pub const fn inputs_type(&self) -> TypeId {
        self.inputs_type
    }

    /// Returns the structural output tuple supplied to normal continuation.
    pub const fn output_type(&self) -> TypeId {
        self.output_type
    }

    /// Returns the sole ordinary continuation block.
    pub const fn normal(&self) -> MirBlockId {
        self.normal
    }

    /// Returns alternate successor blocks in checked label-constraint order.
    pub fn alternates(&self) -> &[MirBlockId] {
        &self.alternates
    }

    /// Returns closed callable symbols referenced by assembly operands in descriptor order.
    pub fn symbols(&self) -> &[MirCallableReference] {
        &self.symbols
    }
}

/// One source-independent structural condition tested by MIR control flow.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirPatternPredicate {
    /// The subject equals one canonical typed literal value.
    Literal(ConstantValueId),
    /// The subject equals one checked open or closed constant term.
    Constant(ConstantTermId),
    /// The nullable subject is absent.
    NullableAbsent,
    /// The nullable subject is present.
    NullablePresent,
    /// The named union has one active variant.
    ActiveUnionVariant(UnionVariantSymbolId),
    /// The subject has one named product shape.
    ProductShape(StructSymbolId),
    /// The subject has one tuple arity.
    TupleShape(u32),
    /// The subject has one fixed array length.
    ArrayShape(u32),
    /// The subject is available through owned indirection.
    OwnedTarget,
}

impl From<bray_bound_tree::PatternPredicate> for MirPatternPredicate {
    fn from(predicate: bray_bound_tree::PatternPredicate) -> Self {
        match predicate {
            bray_bound_tree::PatternPredicate::Literal(literal) => Self::Literal(literal.value()),
            bray_bound_tree::PatternPredicate::Constant(term) => Self::Constant(term),
            bray_bound_tree::PatternPredicate::NullableAbsent => Self::NullableAbsent,
            bray_bound_tree::PatternPredicate::NullablePresent => Self::NullablePresent,
            bray_bound_tree::PatternPredicate::ActiveUnionVariant(variant) => {
                Self::ActiveUnionVariant(variant)
            }
            bray_bound_tree::PatternPredicate::ProductShape(product) => Self::ProductShape(product),
            bray_bound_tree::PatternPredicate::TupleShape(arity) => Self::TupleShape(arity),
            bray_bound_tree::PatternPredicate::ArrayShape(length) => Self::ArrayShape(length),
            bray_bound_tree::PatternPredicate::OwnedTarget => Self::OwnedTarget,
        }
    }
}

/// One control-flow transfer and its block arguments.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirEdge {
    pub(crate) target: MirBlockId,
    pub(crate) arguments: Arc<[MirOperand]>,
}

impl MirEdge {
    /// Creates an edge from its target and ordered block arguments.
    pub fn new(target: MirBlockId, arguments: impl IntoIterator<Item = MirOperand>) -> Self {
        Self {
            target,
            arguments: shared_slice(arguments),
        }
    }

    /// Returns the destination block.
    pub const fn target(&self) -> MirBlockId {
        self.target
    }

    /// Returns destination block arguments in parameter order.
    pub fn arguments(&self) -> &[MirOperand] {
        &self.arguments
    }
}

/// Ordered phase of checked cleanup control flow.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirCleanupPhase {
    /// Request cancellation for every selected task without waiting.
    TaskCancellation,
    /// Resolve task and ordinary lifecycle obligations after cancellation broadcast.
    LifecycleResolution,
}

/// Control and report ownership of one enclosing cleanup collection.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirCleanupState {
    /// No failure or incident has initialized the collection's report.
    Normal,
    /// Cleanup retains incidents without changing the original control outcome.
    Incidents,
    /// Cancellation owns the report, including any retained incidents.
    Cancelled,
    /// A primary panic owns the report, including later cleanup incidents.
    Panicked,
}

impl MirCleanupState {
    /// Returns the compiler-owned discriminant stored in the collection.
    pub const fn code(self) -> u32 {
        match self {
            Self::Normal => 0,
            Self::Incidents => 1,
            Self::Cancelled => 2,
            Self::Panicked => 3,
        }
    }
}

/// A control-flow edge whose target performs one checked cleanup phase.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirCleanupEdge {
    phase: MirCleanupPhase,
    pub(crate) edge: MirEdge,
}

/// Failure successor of one synchronous Bray call, retaining its report ownership.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirCallFailureEdge {
    pub(crate) target: MirBlockId,
    pub(crate) report: MirPlace,
}

impl MirCallFailureEdge {
    /// Creates a failure successor that stores the propagated report before transfer.
    pub const fn new(target: MirBlockId, report: MirPlace) -> Self {
        Self { target, report }
    }

    /// Returns the block entered after storing the propagated report.
    pub const fn target(&self) -> MirBlockId {
        self.target
    }

    /// Returns the caller-owned destination for the propagated report.
    pub const fn report(&self) -> &MirPlace {
        &self.report
    }
}

impl MirCleanupEdge {
    /// Creates a cleanup edge with an explicit phase.
    pub const fn new(phase: MirCleanupPhase, edge: MirEdge) -> Self {
        Self { phase, edge }
    }

    /// Returns the cleanup phase entered by this edge.
    pub const fn phase(&self) -> MirCleanupPhase {
        self.phase
    }

    /// Returns the underlying block transfer.
    pub const fn edge(&self) -> &MirEdge {
        &self.edge
    }
}

/// One constant dispatch case in a MIR switch.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirSwitchCase {
    value: ConstantValueId,
    pub(crate) edge: MirEdge,
}

impl MirSwitchCase {
    /// Creates a dispatch case from its canonical constant and destination.
    pub const fn new(value: ConstantValueId, edge: MirEdge) -> Self {
        Self { value, edge }
    }

    /// Returns the canonical case value.
    pub const fn value(&self) -> ConstantValueId {
        self.value
    }

    /// Returns the selected destination.
    pub const fn edge(&self) -> &MirEdge {
        &self.edge
    }
}

/// Completed, panicked, and cancelled successors of a run-result forwarding operation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirRunResultEdges {
    variants: MirRunResultVariants,
    pub(crate) completed: MirEdge,
    pub(crate) panicked: MirCleanupEdge,
    pub(crate) cancelled: MirCleanupEdge,
}

/// Exact union variants used to form one compiler-known run result.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MirRunResultVariants {
    completed: UnionVariantSymbolId,
    panicked: UnionVariantSymbolId,
    cancelled: UnionVariantSymbolId,
}

impl MirRunResultVariants {
    /// Creates the three distinct compiler-known run-result variants.
    pub const fn new(
        completed: UnionVariantSymbolId,
        panicked: UnionVariantSymbolId,
        cancelled: UnionVariantSymbolId,
    ) -> Self {
        Self {
            completed,
            panicked,
            cancelled,
        }
    }

    /// Returns the normal completion variant.
    pub const fn completed(self) -> UnionVariantSymbolId {
        self.completed
    }

    /// Returns the panic propagation variant.
    pub const fn panicked(self) -> UnionVariantSymbolId {
        self.panicked
    }

    /// Returns the cooperative cancellation variant.
    pub const fn cancelled(self) -> UnionVariantSymbolId {
        self.cancelled
    }
}

/// Reason a protected frame voluntarily suspended.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirSuspensionKind {
    /// The frame is waiting for a directly composed child frame.
    Awaited,
    /// The frame yielded so another ready task can run.
    Yield,
    /// The frame is waiting for one runtime task event.
    TaskEvent,
}

impl MirSuspensionKind {
    /// Returns the stable machine-readable suspension name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Awaited => "awaited",
            Self::Yield => "yield",
            Self::TaskEvent => "task_event",
        }
    }
}

impl MirRunResultEdges {
    /// Creates the three distinct run-result successors.
    pub fn new(
        completed: (UnionVariantSymbolId, MirEdge),
        panicked: (UnionVariantSymbolId, MirCleanupEdge),
        cancelled: (UnionVariantSymbolId, MirCleanupEdge),
    ) -> Self {
        Self {
            variants: MirRunResultVariants::new(completed.0, panicked.0, cancelled.0),
            completed: completed.1,
            panicked: panicked.1,
            cancelled: cancelled.1,
        }
    }

    /// Returns the completed variant selected by checked lowering.
    pub const fn completed_variant(&self) -> UnionVariantSymbolId {
        self.variants.completed()
    }

    /// Returns the normal completion successor.
    pub const fn completed(&self) -> &MirEdge {
        &self.completed
    }

    /// Returns the panicked variant selected by checked lowering.
    pub const fn panicked_variant(&self) -> UnionVariantSymbolId {
        self.variants.panicked()
    }

    /// Returns the panic cleanup successor.
    pub const fn panicked(&self) -> &MirCleanupEdge {
        &self.panicked
    }

    /// Returns the cancelled variant selected by checked lowering.
    pub const fn cancelled_variant(&self) -> UnionVariantSymbolId {
        self.variants.cancelled()
    }

    /// Returns the cancellation cleanup successor.
    pub const fn cancelled(&self) -> &MirCleanupEdge {
        &self.cancelled
    }
}

/// Explicit control-flow operation that ends one MIR block.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirTerminatorKind {
    /// Continue at one destination.
    Goto(MirEdge),
    /// Select one of two destinations from a boolean condition.
    Branch {
        /// Checked boolean condition.
        condition: MirOperand,
        /// Destination when the condition is true.
        then_edge: MirEdge,
        /// Destination when the condition is false.
        else_edge: MirEdge,
    },
    /// Select a successor by applying one checked structural pattern predicate.
    PatternBranch {
        /// Subject value inspected by the predicate.
        subject: MirOperand,
        /// Exact predicate selected by pattern checking.
        predicate: MirPatternPredicate,
        /// Destination when the predicate matches.
        matched: MirEdge,
        /// Destination when the predicate does not match.
        unmatched: MirEdge,
    },
    /// Advance one compiler-known half-open range cursor.
    RangeIterate {
        /// Mutable range cursor storage retained across iteration steps.
        cursor: MirPlace,
        /// Checked integer element type produced on the item edge.
        element_type: TypeId,
        /// Item block receiving the produced element as its sole parameter.
        item: MirBlockId,
        /// Destination reached on natural exhaustion.
        exhausted: MirEdge,
    },
    /// Dispatch on a checked value using canonical constant cases.
    Switch {
        /// Checked discriminant.
        discriminant: MirOperand,
        /// Cases in deterministic source order.
        cases: Arc<[MirSwitchCase]>,
        /// Destination when no case matches.
        otherwise: MirEdge,
    },
    /// Execute target-gated assembly that may transfer to one typed external label.
    ///
    /// The separate payload keeps assembly descriptors out of ordinary terminator slots.
    InlineAssembly(Box<MirInlineAssemblyTerminator>),
    /// Return the ordinary payload and any retained cleanup report from this unit.
    Return {
        /// Ordinary result payload, absent for a void result.
        value: Option<MirOperand>,
        /// Owned incidents preserved without changing normal completion.
        report: Option<MirOperand>,
    },
    /// End a path that cannot continue.
    Unreachable,
    /// Suspend a protected frame and retain its checked resume state.
    Suspend {
        /// Reason this frame suspended.
        kind: MirSuspensionKind,
        /// Opaque event identity used by event-driven suspensions.
        payload: Option<MirOperand>,
        /// State entered when execution resumes.
        resume_state: MirFrameStateId,
        /// Destination used after the frame is resumed.
        resume: MirEdge,
        /// Cleanup entered when current-run cancellation is observed.
        cancellation: MirCleanupEdge,
        /// Selected private suspension-registration ABI role.
        registration: crate::MirRuntimeReference,
        /// Selected private wake ABI role.
        wake: crate::MirRuntimeReference,
    },
    /// Forward completed, panicked, or cancelled run state without collapsing outcomes.
    ForwardRunResult {
        /// Run-result value being inspected.
        result: MirOperand,
        /// Distinct successor edges.
        edges: MirRunResultEdges,
    },
    /// Transfer a normal report after a call proved unable to unwind.
    TakeCallReport {
        /// Continuation receiving the ordinary call result.
        completed: MirEdge,
        /// Destination receiving the call's owned report.
        report: crate::MirPlace,
    },
    /// Continue after a call with distinct normal, panic, and cancellation paths.
    CheckCallOutcome {
        /// Normal continuation after the call completed.
        completed: MirEdge,
        /// Destination for an owned report accompanying normal completion, when observed.
        completed_report: Option<crate::MirPlace>,
        /// Abnormal continuation receiving the propagated panic report.
        panicked: MirCallFailureEdge,
        /// Cancellation continuation after ownership transferred into the call.
        cancelled: MirCallFailureEdge,
    },
    /// Enter phase-one cleanup.
    BeginCleanup(MirCleanupEdge),
    /// Continue from phase one into phase-two lifecycle resolution.
    ContinueCleanup(MirCleanupEdge),
    /// Abandon normal continuation with ownership of a panic report.
    Panic {
        /// Panic report being transferred.
        report: MirOperand,
        /// Cleanup entered before propagation.
        cleanup: MirCleanupEdge,
    },
    /// Forward an already-cleaned panic report, terminating if the native caller has no outcome destination.
    PropagatePanic {
        /// Owned panic report being propagated.
        report: MirOperand,
        /// Terminal report consumer for a caller without an outcome destination.
        runtime: crate::MirRuntimeReference,
    },
    /// Forward cancellation, terminating if the native caller has no outcome destination.
    PropagateCancellation {
        /// Owned cleanup incidents retained during cancellation.
        report: MirOperand,
        /// Terminal report consumer for a caller without an outcome destination.
        runtime: crate::MirRuntimeReference,
    },
    /// Abandon normal continuation because the current run was cancelled.
    CancelCurrentRun {
        /// Cleanup entered before propagation.
        cleanup: MirCleanupEdge,
    },
}

/// One source-correlated MIR terminator.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirTerminator {
    source: MirSourceAnchor,
    pub(crate) kind: MirTerminatorKind,
}

impl MirTerminator {
    /// Creates a terminator from its provenance and explicit control-flow operation.
    pub const fn new(source: MirSourceAnchor, kind: MirTerminatorKind) -> Self {
        Self { source, kind }
    }

    /// Returns the terminator's source provenance.
    pub const fn source(&self) -> &MirSourceAnchor {
        &self.source
    }

    /// Returns the explicit control-flow operation.
    pub const fn kind(&self) -> &MirTerminatorKind {
        &self.kind
    }
}

impl MirTerminatorKind {
    /// Rewrites explicit edges in execution-selection order, leaving implicit result edges intact.
    pub fn try_for_each_edge_mut<E>(
        &mut self,
        mut visit: impl FnMut(&mut MirEdge) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Goto(edge) => visit(edge)?,
            Self::Branch {
                then_edge,
                else_edge,
                ..
            } => {
                visit(then_edge)?;
                visit(else_edge)?;
            }
            Self::PatternBranch {
                matched, unmatched, ..
            } => {
                visit(matched)?;
                visit(unmatched)?;
            }
            Self::RangeIterate { exhausted, .. } => visit(exhausted)?,
            Self::Switch {
                cases, otherwise, ..
            } => {
                // A rewritten terminator owns its cases independently of any retained snapshot.
                for case in Arc::make_mut(cases) {
                    visit(&mut case.edge)?;
                }

                visit(otherwise)?;
            }
            Self::Suspend {
                resume,
                cancellation,
                ..
            } => {
                visit(resume)?;
                visit(&mut cancellation.edge)?;
            }
            Self::ForwardRunResult { edges, .. } => {
                visit(&mut edges.completed)?;
                visit(&mut edges.panicked.edge)?;
                visit(&mut edges.cancelled.edge)?;
            }
            Self::CheckCallOutcome { completed, .. } | Self::TakeCallReport { completed, .. } => {
                visit(completed)?
            }
            Self::BeginCleanup(cleanup)
            | Self::ContinueCleanup(cleanup)
            | Self::Panic { cleanup, .. }
            | Self::CancelCurrentRun { cleanup } => visit(&mut cleanup.edge)?,
            Self::InlineAssembly(_)
            | Self::Return { .. }
            | Self::Unreachable
            | Self::PropagatePanic { .. }
            | Self::PropagateCancellation { .. } => {}
        }

        Ok(())
    }

    /// Visits explicit edges in execution-selection order, excluding implicit result edges.
    pub fn for_each_edge<'unit>(&'unit self, mut visit: impl FnMut(&'unit MirEdge)) {
        match self {
            Self::Goto(edge) => visit(edge),
            Self::Branch {
                then_edge,
                else_edge,
                ..
            } => {
                visit(then_edge);
                visit(else_edge);
            }
            Self::PatternBranch {
                matched, unmatched, ..
            } => {
                visit(matched);
                visit(unmatched);
            }
            Self::RangeIterate { exhausted, .. } => visit(exhausted),
            Self::Switch {
                cases, otherwise, ..
            } => {
                for case in cases.iter() {
                    visit(&case.edge);
                }

                visit(otherwise);
            }
            Self::Suspend {
                resume,
                cancellation,
                ..
            } => {
                visit(resume);
                visit(&cancellation.edge);
            }
            Self::ForwardRunResult { edges, .. } => {
                visit(&edges.completed);
                visit(&edges.panicked.edge);
                visit(&edges.cancelled.edge);
            }
            Self::CheckCallOutcome { completed, .. } | Self::TakeCallReport { completed, .. } => {
                visit(completed);
            }
            Self::BeginCleanup(cleanup)
            | Self::ContinueCleanup(cleanup)
            | Self::Panic { cleanup, .. }
            | Self::CancelCurrentRun { cleanup } => visit(&cleanup.edge),
            Self::InlineAssembly(_)
            | Self::Return { .. }
            | Self::Unreachable
            | Self::PropagatePanic { .. }
            | Self::PropagateCancellation { .. } => {}
        }
    }

    /// Visits every control-flow successor in deterministic operand order.
    pub fn for_each_successor(&self, mut visit: impl FnMut(MirBlockId)) {
        match self {
            Self::Goto(edge) => visit(edge.target()),
            Self::Branch {
                then_edge,
                else_edge,
                ..
            } => {
                visit(then_edge.target());
                visit(else_edge.target());
            }
            Self::PatternBranch {
                matched, unmatched, ..
            } => {
                visit(matched.target());
                visit(unmatched.target());
            }
            Self::RangeIterate {
                item, exhausted, ..
            } => {
                visit(*item);
                visit(exhausted.target());
            }
            Self::Switch {
                cases, otherwise, ..
            } => {
                for case in cases.iter() {
                    visit(case.edge().target());
                }

                visit(otherwise.target());
            }
            Self::InlineAssembly(assembly) => {
                visit(assembly.normal());

                for alternate in assembly.alternates() {
                    visit(*alternate);
                }
            }
            Self::Suspend {
                resume,
                cancellation,
                ..
            } => {
                visit(resume.target());
                visit(cancellation.edge().target());
            }
            Self::ForwardRunResult { edges, .. } => {
                visit(edges.completed().target());
                visit(edges.panicked().edge().target());
                visit(edges.cancelled().edge().target());
            }
            Self::TakeCallReport { completed, .. } => visit(completed.target()),
            Self::CheckCallOutcome {
                completed,
                panicked,
                cancelled,
                ..
            } => {
                visit(completed.target());
                visit(panicked.target());
                visit(cancelled.target());
            }
            Self::BeginCleanup(cleanup)
            | Self::ContinueCleanup(cleanup)
            | Self::Panic { cleanup, .. }
            | Self::CancelCurrentRun { cleanup } => visit(cleanup.edge().target()),
            Self::Return { .. }
            | Self::Unreachable
            | Self::PropagatePanic { .. }
            | Self::PropagateCancellation { .. } => {}
        }
    }

    /// Returns whether a pattern requires an externally materialized value.
    pub const fn requires_pattern_value_mapping(&self) -> bool {
        matches!(
            self,
            Self::PatternBranch {
                predicate: MirPatternPredicate::Literal(_) | MirPatternPredicate::Constant(_),
                ..
            }
        )
    }

    /// Returns the canonical typed value tested by a literal pattern branch.
    pub const fn pattern_literal_value(&self) -> Option<ConstantValueId> {
        match self {
            Self::PatternBranch {
                predicate: MirPatternPredicate::Literal(literal),
                ..
            } => Some(*literal),
            _ => None,
        }
    }

    /// Returns the closed constant term tested by a pattern branch, when present.
    pub const fn pattern_constant_term(&self) -> Option<ConstantTermId> {
        match self {
            Self::PatternBranch {
                predicate: MirPatternPredicate::Constant(term),
                ..
            } => Some(*term),
            Self::Goto(_)
            | Self::Branch { .. }
            | Self::PatternBranch { .. }
            | Self::RangeIterate { .. }
            | Self::Switch { .. }
            | Self::InlineAssembly(_)
            | Self::Return { .. }
            | Self::Unreachable
            | Self::PropagatePanic { .. }
            | Self::PropagateCancellation { .. }
            | Self::Suspend { .. }
            | Self::ForwardRunResult { .. }
            | Self::CheckCallOutcome { .. }
            | Self::TakeCallReport { .. }
            | Self::BeginCleanup(_)
            | Self::ContinueCleanup(_)
            | Self::Panic { .. }
            | Self::CancelCurrentRun { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        InlineAssemblyContract, InlineAssemblyOperand, InlineAssemblyOperandKind,
        MAX_INLINE_ASSEMBLY_OPERANDS,
    };

    use super::{MirInlineAssemblyTerminator, MirTerminatorKind};
    use crate::{MirBlockId, MirImmediateValue, MirOperand, MirUnitId};

    #[test]
    fn ordinary_mir_slots_do_not_inline_assembly_operand_arrays() {
        assert!(std::mem::size_of::<crate::MirOperation>() <= 512);
        assert!(std::mem::size_of::<super::MirTerminator>() <= 256);
    }

    #[test]
    fn inline_assembly_successors_include_normal_and_every_alternate() {
        let unit = MirUnitId::new(7);
        let normal = MirBlockId::from_slot(unit, 1);
        let first = MirBlockId::from_slot(unit, 2);
        let second = MirBlockId::from_slot(unit, 3);
        let ty = crate::test_support::test_type();
        let constant = crate::test_support::test_constant_value();
        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        operands[0] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Label,
            ty,
            None,
            None,
            None,
            None,
            None,
            0,
            5,
        ));

        let contract = InlineAssemblyContract::try_new(
            constant, constant, constant, constant, constant, operands, 1, "", "label",
        )
        .unwrap_or_else(|| panic!("test assembly contract must validate"));

        let terminator =
            MirTerminatorKind::InlineAssembly(Box::new(MirInlineAssemblyTerminator::new(
                contract,
                MirOperand::Immediate {
                    value: MirImmediateValue::Unit,
                    ty,
                },
                ty,
                ty,
                normal,
                [first, second],
                [],
            )));

        let mut successors = Vec::new();

        terminator.for_each_successor(|successor| successors.push(successor));

        assert_eq!(successors, [normal, first, second]);
    }

    #[test]
    fn edge_rewriting_preserves_arguments_and_stops_at_the_first_failure() {
        let unit = MirUnitId::new(8);
        let ty = crate::test_support::test_type();

        let argument = MirOperand::Immediate {
            value: MirImmediateValue::Unit,
            ty,
        };

        let first = MirBlockId::from_slot(unit, 1);
        let second = MirBlockId::from_slot(unit, 2);
        let replacement = MirBlockId::from_slot(unit, 3);

        let mut terminator = MirTerminatorKind::Branch {
            condition: argument.clone(),
            then_edge: crate::MirEdge::new(first, [argument.clone()]),
            else_edge: crate::MirEdge::new(second, [argument.clone()]),
        };

        let mut visited = Vec::new();

        let result = terminator.try_for_each_edge_mut(|edge| {
            visited.push(edge.target());
            assert_eq!(edge.arguments(), std::slice::from_ref(&argument));
            *edge = crate::MirEdge::new(replacement, edge.arguments().iter().cloned());

            Err(first)
        });

        assert_eq!(result, Err(first));
        assert_eq!(visited, [first]);

        let mut successors = Vec::new();

        terminator.for_each_successor(|block| successors.push(block));
        assert_eq!(successors, [replacement, second]);
    }
}
