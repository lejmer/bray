use bray_symbols::BorrowKind;

use crate::{
    MirAsyncOperation, MirBlockId, MirCallReportEdge, MirCleanupPhase, MirEdge, MirHostOperation, MirOperand,
    MirOperationKind, MirPlace, MirProjection, MirStorageId, MirStoreKind, MirTerminatorKind,
};

/// How an operation, a terminator or an edge acts on one storage place.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirPlaceEffect {
    /// Reads the value without consuming it.
    Read,
    /// Consumes the value and leaves the place uninitialized.
    Move,
    /// Writes a value into a place that holds none.
    Initialize,
    /// Replaces the value. The old value ends first.
    Assign,
    /// Borrows the place.
    Borrow(BorrowKind),
    /// Changes the value in place, and the place stays initialized.
    Update,
    /// Ends the value and leaves the place uninitialized.
    End,
}

/// One successor of a terminator, with the storage effects of the edge that reaches it.
#[derive(Clone, Copy, Debug)]
pub struct MirSuccessor<'unit> {
    target: MirBlockId,
    arguments: &'unit [MirOperand],
    written: Option<&'unit MirPlace>,
    returned: Option<MirStorageId>,
}

impl<'unit> MirSuccessor<'unit> {
    const fn block(target: MirBlockId) -> Self {
        Self {
            target,
            arguments: &[],
            written: None,
            returned: None,
        }
    }

    fn edge(edge: &'unit MirEdge) -> Self {
        Self {
            target: edge.target(),
            arguments: edge.arguments(),
            written: None,
            returned: None,
        }
    }

    fn reported(edge: &'unit MirCallReportEdge, returned: Option<MirStorageId>) -> Self {
        Self {
            written: Some(edge.report()),
            returned,
            ..Self::edge(edge.edge())
        }
    }

    /// Returns the block this edge reaches.
    pub const fn target(&self) -> MirBlockId {
        self.target
    }

    /// Returns the operands this edge passes to the target's block parameters.
    pub const fn arguments(&self) -> &'unit [MirOperand] {
        self.arguments
    }

    /// Visits the effects that happen only on this edge: the edge arguments it reads or moves, the outcome report a
    /// call writes for this successor, and the input that a failed operation hands back.
    pub fn for_each_place_effect(&self, mut visit: impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)) {
        for argument in self.arguments {
            argument.for_each_operand(|operand| visit_operand(operand, &mut visit));
        }

        if let Some(place) = self.written {
            visit_place(place, MirPlaceEffect::Initialize, &mut visit);
        }

        if let Some(storage) = self.returned {
            visit(storage, &[], MirPlaceEffect::Initialize);
        }
    }
}

impl MirOperationKind {
    /// Visits every storage place the operation acts on, in evaluation order.
    pub fn for_each_place_effect(&self, mut visit: impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)) {
        self.for_each_operand(|operand| visit_operand(operand, &mut visit));

        if let Some(collection) = self.cleanup_collection() {
            for place in collection.places() {
                visit_place(place, MirPlaceEffect::Update, &mut visit);
            }
        }

        match self {
            Self::Store { kind, destination, .. } => {
                let effect = match kind {
                    MirStoreKind::Initialize => MirPlaceEffect::Initialize,
                    MirStoreKind::Assign => MirPlaceEffect::Assign,
                };

                visit_place(destination, effect, &mut visit);
            }
            Self::Host(MirHostOperation::MaterializeStatic { place }) => {
                visit_place(place, MirPlaceEffect::Initialize, &mut visit);
            }
            Self::SuppressReport { report, incident, .. } => {
                visit_place(report, MirPlaceEffect::Update, &mut visit);
                visit_place(incident, MirPlaceEffect::Update, &mut visit);
            }
            Self::Borrow { kind, place } => visit_place(place, MirPlaceEffect::Borrow(*kind), &mut visit),
            Self::Quiesce { place, .. }
            | Self::ReleaseBuffer { place, .. }
            | Self::Cleanup {
                phase: MirCleanupPhase::TaskCancellation, place, ..
            } => {
                visit_place(place, MirPlaceEffect::Update, &mut visit);
            }
            Self::Destroy { place, .. }
            | Self::ReleaseOwnedStorage { place, .. }
            | Self::Cleanup {
                phase: MirCleanupPhase::LifecycleResolution, place, ..
            } => {
                visit_place(place, MirPlaceEffect::End, &mut visit);
            }
            Self::Async(operation) => visit_async_operation(operation, &mut visit),
            Self::Memory(memory) => {
                if let (Some(place), Some(effect)) = (memory.accessed(), memory.pointee_effect()) {
                    visit_place(place, effect, &mut visit);
                }
            }
            Self::AnonymousCallable(_)
            | Self::DeclaredCallable(_)
            | Self::TraitView { .. }
            | Self::TraitViewMethod { .. }
            | Self::Unary { .. }
            | Self::Binary { .. }
            | Self::Aggregate(_)
            | Self::Construct(_)
            | Self::Convert { .. }
            | Self::NumericConversion { .. }
            | Self::NullableQuery(_)
            | Self::PatternProjection { .. }
            | Self::Call(_)
            | Self::Text(_)
            | Self::PanicReport(_)
            | Self::AdmitOutgoing { .. }
            | Self::DischargeOutgoing { .. }
            | Self::Host(_) => {}
        }
    }
}

impl MirTerminatorKind {
    /// Visits the storage places the terminator acts on before it selects a successor.
    pub fn for_each_place_effect(&self, mut visit: impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)) {
        self.for_each_input(|operand| visit_operand(operand, &mut visit));

        if let Self::RangeIterate { cursor, .. } = self {
            visit_place(cursor, MirPlaceEffect::Update, &mut visit);
        }
    }

    /// Visits every control-flow successor with its edge, in deterministic operand order.
    pub fn for_each_successor_edge<'unit>(&'unit self, mut visit: impl FnMut(MirSuccessor<'unit>)) {
        match self {
            Self::Goto(edge) => visit(MirSuccessor::edge(edge)),
            Self::Branch { then_edge, else_edge, .. }
            | Self::PatternBranch { matched: then_edge, unmatched: else_edge, .. } => {
                visit(MirSuccessor::edge(then_edge));
                visit(MirSuccessor::edge(else_edge));
            }
            Self::RangeIterate { item, exhausted, .. } => {
                visit(MirSuccessor::block(*item));
                visit(MirSuccessor::edge(exhausted));
            }
            Self::Switch { cases, otherwise, .. } => {
                for case in cases.iter() {
                    visit(MirSuccessor::edge(case.edge()));
                }

                visit(MirSuccessor::edge(otherwise));
            }
            Self::InlineAssembly(assembly) => {
                visit(MirSuccessor::block(assembly.normal()));

                for alternate in assembly.alternates() {
                    visit(MirSuccessor::block(*alternate));
                }
            }
            Self::Suspend { resume, cancellation, .. } => {
                visit(MirSuccessor::edge(resume));
                visit(MirSuccessor::edge(cancellation.edge()));
            }
            Self::ForwardRunResult { edges, .. } => {
                visit(MirSuccessor::edge(edges.completed()));
                visit(MirSuccessor::edge(edges.panicked().edge()));
                visit(MirSuccessor::edge(edges.cancelled().edge()));
            }
            Self::CheckCallReport { completed, reported } => {
                visit(MirSuccessor::edge(completed));
                visit(MirSuccessor::reported(reported, None));
            }
            Self::CheckCallOutcome {
                completed,
                reported,
                panicked,
                cancelled,
                returned_input,
            } => {
                visit(MirSuccessor::edge(completed));

                if let Some(reported) = reported {
                    visit(MirSuccessor::reported(reported, None));
                }

                visit(MirSuccessor::reported(panicked, *returned_input));
                visit(MirSuccessor::reported(cancelled, *returned_input));
            }
            Self::BeginCleanup(cleanup)
            | Self::ContinueCleanup(cleanup)
            | Self::Panic { cleanup, .. }
            | Self::CancelCurrentRun { cleanup } => visit(MirSuccessor::edge(cleanup.edge())),
            Self::Return { .. }
            | Self::Unreachable
            | Self::PropagatePanic { .. }
            | Self::PropagateCancellation { .. } => {}
        }
    }

    /// Visits every control-flow successor in deterministic operand order.
    pub fn for_each_successor(&self, mut visit: impl FnMut(MirBlockId)) {
        self.for_each_successor_edge(|successor| visit(successor.target()));
    }
}

fn visit_async_operation(
    operation: &MirAsyncOperation,
    visit: &mut impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect),
) {
    match operation {
        MirAsyncOperation::MoveInactiveFrame { source, destination, .. } => {
            visit_place(source, MirPlaceEffect::Move, visit);
            visit_place(destination, MirPlaceEffect::Initialize, visit);
        }
        MirAsyncOperation::ResumeFrame { storage, .. } => visit(*storage, &[], MirPlaceEffect::Update),
        MirAsyncOperation::CommitAwaitedCompletion { completion: Some(storage), .. } => {
            visit(*storage, &[], MirPlaceEffect::Initialize);
        }
        MirAsyncOperation::RequestTaskCancellation { task, .. } | MirAsyncOperation::ResolveTask { task, .. } => {
            visit_place(task, MirPlaceEffect::Update, visit);
        }
        MirAsyncOperation::TransferCleanupIncident { incident, report, .. } => {
            visit_place(incident, MirPlaceEffect::Move, visit);
            visit_place(report, MirPlaceEffect::Update, visit);
        }
        // The awaited child writes its completion storage only when the parent commits it.
        MirAsyncOperation::ComposeAwaitedFrame { .. }
        | MirAsyncOperation::CommitAwaitedCompletion { completion: None, .. }
        | MirAsyncOperation::CreateFrame { .. }
        | MirAsyncOperation::StartTask { .. }
        | MirAsyncOperation::ObserveFrameCancellation
        | MirAsyncOperation::ObserveCurrentRunCancellation { .. }
        | MirAsyncOperation::PublishTerminalState { .. }
        | MirAsyncOperation::BroadcastInactiveFrame { .. }
        | MirAsyncOperation::ResolveInactiveFrame { .. }
        | MirAsyncOperation::QuiesceInactiveFrame { .. }
        | MirAsyncOperation::DestroyInactiveFrame { .. }
        | MirAsyncOperation::DestroyTerminalTask { .. } => {}
    }
}

fn visit_operand(operand: &MirOperand, visit: &mut impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)) {
    match operand {
        MirOperand::Copy(place) => visit_place(place, MirPlaceEffect::Read, visit),
        MirOperand::Move(place) => visit_place(place, MirPlaceEffect::Move, visit),
        MirOperand::Value(_)
        | MirOperand::Constant { .. }
        | MirOperand::ConstantTerm { .. }
        | MirOperand::Immediate { .. } => {}
    }
}

fn visit_place(
    place: &MirPlace,
    effect: MirPlaceEffect,
    visit: &mut impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect),
) {
    visit(place.storage(), place.projections(), effect);
}

#[cfg(test)]
mod tests {
    use super::MirPlaceEffect;
    use crate::{
        MirBlockId, MirCallReportEdge, MirEdge, MirOperand, MirOperationKind, MirPlace, MirStorageId, MirStoreKind,
        MirTerminatorKind, MirUnitId,
    };

    fn place(slot: u32) -> MirPlace {
        MirPlace::new(
            MirStorageId::from_slot(MirUnitId::new(9), slot),
            [],
            crate::test_support::test_type(),
        )
    }

    fn block(slot: u32) -> MirBlockId {
        MirBlockId::from_slot(MirUnitId::new(9), slot)
    }

    fn effects(visit: impl FnOnce(&mut dyn FnMut(MirStorageId, MirPlaceEffect))) -> Vec<(u32, MirPlaceEffect)> {
        let mut effects = Vec::new();

        visit(&mut |storage, effect| effects.push((storage.slot(), effect)));

        effects
    }

    #[test]
    fn a_store_reads_its_value_before_it_writes_the_destination() {
        let store = MirOperationKind::Store {
            kind: MirStoreKind::Initialize,
            destination: place(0),
            value: MirOperand::Move(place(1)),
        };

        let observed = effects(|visit| store.for_each_place_effect(|storage, _, effect| visit(storage, effect)));

        assert_eq!(observed, [(1, MirPlaceEffect::Move), (0, MirPlaceEffect::Initialize)]);
    }

    #[test]
    fn a_call_outcome_writes_each_report_and_hands_back_an_input_only_on_failure() {
        let terminator = MirTerminatorKind::CheckCallOutcome {
            completed: MirEdge::new(block(1), [MirOperand::Move(place(0))]),
            reported: Some(Box::new(MirCallReportEdge::new(
                MirEdge::new(block(4), [MirOperand::Move(place(0))]),
                place(3),
            ))),
            panicked: MirCallReportEdge::new(MirEdge::new(block(2), []), place(1)),
            cancelled: MirCallReportEdge::new(MirEdge::new(block(3), []), place(2)),
            returned_input: Some(place(4).storage()),
        };

        let mut successors = Vec::new();

        terminator.for_each_successor_edge(|successor| {
            let observed =
                effects(|visit| successor.for_each_place_effect(|storage, _, effect| visit(storage, effect)));

            successors.push((successor.target().slot(), observed));
        });

        assert_eq!(
            successors,
            [
                (1, vec![(0, MirPlaceEffect::Move)]),
                (4, vec![(0, MirPlaceEffect::Move), (3, MirPlaceEffect::Initialize)]),
                (
                    2,
                    vec![
                        (1, MirPlaceEffect::Initialize),
                        (4, MirPlaceEffect::Initialize)
                    ]
                ),
                (
                    3,
                    vec![
                        (2, MirPlaceEffect::Initialize),
                        (4, MirPlaceEffect::Initialize)
                    ]
                ),
            ]
        );
    }
}
