use crate::{
    MirAsyncOperation, MirBlock, MirBlockId, MirCall, MirCallTarget, MirEdge, MirFrameInitializer,
    MirHostOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPanicCause,
    MirPlace, MirProjectionKind, MirStorage, MirStorageId, MirTaskTerminalState, MirTerminator,
    MirTerminatorKind, MirUnit, MirValue, MirValueId,
};

/// Controls deterministic traversal of immutable MIR.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirVisitControl {
    /// Visit the current element's owned children and later siblings.
    Continue,
    /// Skip the current element's owned children and continue with later siblings.
    Skip,
    /// Stop the walk immediately.
    Stop,
}

/// Callback interface for deterministic serial MIR traversal.
pub trait MirVisitor {
    /// Visits the MIR unit before any contained table.
    fn visit_unit(&mut self, _unit: &MirUnit) -> MirVisitControl {
        MirVisitControl::Continue
    }

    /// Visits one storage allocation.
    fn visit_storage(&mut self, _id: MirStorageId, _storage: &MirStorage) -> MirVisitControl {
        MirVisitControl::Continue
    }

    /// Visits one value.
    fn visit_value(&mut self, _id: MirValueId, _value: &MirValue) -> MirVisitControl {
        MirVisitControl::Continue
    }

    /// Visits one block before its operations and terminator.
    fn visit_block(&mut self, _id: MirBlockId, _block: &MirBlock) -> MirVisitControl {
        MirVisitControl::Continue
    }

    /// Visits one operation in block execution order.
    fn visit_operation(
        &mut self,
        _id: MirOperationId,
        _operation: &MirOperation,
    ) -> MirVisitControl {
        MirVisitControl::Continue
    }

    /// Visits one block terminator after its operations.
    fn visit_terminator(
        &mut self,
        _block: MirBlockId,
        _terminator: &MirTerminator,
    ) -> MirVisitControl {
        MirVisitControl::Continue
    }
}

/// Walks one immutable MIR unit in deterministic table and block order.
pub fn walk_mir_unit<V: MirVisitor + ?Sized>(unit: &MirUnit, visitor: &mut V) {
    match visitor.visit_unit(unit) {
        MirVisitControl::Continue => {}
        MirVisitControl::Skip | MirVisitControl::Stop => return,
    }

    for (index, storage) in unit.storages().iter().enumerate() {
        let Some(slot) = u32::try_from(index).ok() else {
            return;
        };

        let id = MirStorageId::from_slot(unit.unit(), slot);

        if visitor.visit_storage(id, storage) == MirVisitControl::Stop {
            return;
        }
    }

    for (index, value) in unit.values().iter().enumerate() {
        let Some(slot) = u32::try_from(index).ok() else {
            return;
        };

        let id = MirValueId::from_slot(unit.unit(), slot);

        if visitor.visit_value(id, value) == MirVisitControl::Stop {
            return;
        }
    }

    for (index, block) in unit.blocks().iter().enumerate() {
        let Some(slot) = u32::try_from(index).ok() else {
            return;
        };

        let block_id = MirBlockId::from_slot(unit.unit(), slot);

        match visitor.visit_block(block_id, block) {
            MirVisitControl::Continue => {}
            MirVisitControl::Skip => continue,
            MirVisitControl::Stop => return,
        }

        for operation_id in block.operations() {
            let Some(operation) = unit.operation(*operation_id) else {
                return;
            };

            if visitor.visit_operation(*operation_id, operation) == MirVisitControl::Stop {
                return;
            }
        }

        if visitor.visit_terminator(block_id, block.terminator()) == MirVisitControl::Stop {
            return;
        }
    }
}

impl MirOperationKind {
    /// Visits callback entries retained by this logical operation.
    pub fn for_each_retained_block(&self, mut visit: impl FnMut(MirBlockId)) {
        if let Some(retention) = self
            .cleanup_collection()
            .and_then(|collection| collection.retention())
        {
            visit(retention.broadcast());
        }
    }

    /// Visits evaluated operands, including storage selectors, in execution order.
    ///
    /// Addressed storage is not a value operand. Operations such as frame moves also have
    /// explicit storage effects that callers must handle independently.
    pub fn for_each_operand(&self, mut visit: impl FnMut(&MirOperand)) {
        if let Some(collection) = self.cleanup_collection() {
            for place in collection.places() {
                visit_place_operands(place, &mut visit);
            }
        }

        match self {
            Self::Store {
                destination, value, ..
            } => {
                visit_place_operands(destination, &mut visit);
                visit_operand(value, &mut visit);
            }
            Self::TakeIncomingReport {
                destination,
                normal_report,
            } => {
                visit_place_operands(destination, &mut visit);

                if let Some(report) = normal_report {
                    visit_operand(report, &mut visit);
                }
            }
            Self::SuppressReport {
                report, incident, ..
            } => {
                visit_place_operands(report, &mut visit);
                visit_place_operands(incident, &mut visit);
            }
            Self::Borrow { place, .. }
            | Self::Quiesce { place, .. }
            | Self::ReleaseBuffer { place, .. }
            | Self::Cleanup { place, .. } => visit_place_operands(place, &mut visit),
            Self::Destroy {
                place, abandoned, ..
            } => {
                visit_place_operands(place, &mut visit);

                if let Some(abandoned) = abandoned {
                    visit_operand(abandoned, &mut visit);
                }
            }
            Self::TraitView { operand, .. }
            | Self::TraitViewMethod { operand, .. }
            | Self::Unary { operand, .. }
            | Self::Convert { operand, .. }
            | Self::NumericConversion { operand, .. } => visit_operand(operand, &mut visit),
            Self::Binary { left, right, .. } => {
                visit_operand(left, &mut visit);
                visit_operand(right, &mut visit);
            }
            Self::Aggregate(aggregate) => {
                for operand in aggregate.operands() {
                    visit_operand(operand, &mut visit);
                }
            }
            Self::Construct(construction) => {
                for input in construction.inputs() {
                    visit_operand(input.value(), &mut visit);
                }
            }
            Self::NullableQuery(query) => visit_operand(query.operand(), &mut visit),
            Self::PatternProjection { subject, .. } => visit_operand(subject, &mut visit),
            Self::Call(call) => visit_call_operands(call, &mut visit),
            Self::Memory(operation) => {
                for operand in operation.operands() {
                    visit_operand(operand, &mut visit);
                }
            }
            Self::Text(operation) => {
                for operand in operation.operands() {
                    visit_operand(operand, &mut visit);
                }
            }
            Self::PanicReport(cause) => match cause {
                MirPanicCause::Message(operand) | MirPanicCause::ExplicitTestFailure(operand) => {
                    visit_operand(operand, &mut visit);
                }
                MirPanicCause::Assertion(message) => {
                    if let Some(message) = message {
                        visit_operand(message, &mut visit);
                    }
                }
                MirPanicCause::MemoryLayoutSizeOverflow
                | MirPanicCause::MemoryLayoutUnsupportedAlignment => {}
            },
            Self::Async(operation) => visit_async_operands(operation, &mut visit),
            Self::Host(operation) => match operation {
                crate::MirHostOperation::MaterializeStatic { place } => {
                    visit_place_operands(place, &mut visit);
                }
                crate::MirHostOperation::InitializeRuntime { .. }
                | crate::MirHostOperation::SelectTestEntry { .. }
                | crate::MirHostOperation::ExecuteRoot { .. }
                | crate::MirHostOperation::ObserveRootTerminal { .. }
                | crate::MirHostOperation::ResolveRootTerminal { .. }
                | crate::MirHostOperation::BeginProductEntry
                | crate::MirHostOperation::BeginStaticCleanup
                | crate::MirHostOperation::ReportCleanupIncidents { .. }
                | crate::MirHostOperation::StructuredShutdown { .. } => {}
            },
            Self::AdmitOutgoing { owner, .. } | Self::DischargeOutgoing { owner, .. } => {
                if let crate::MirOutgoingOwner::FrameFactory(callee) = owner {
                    visit_operand(callee, &mut visit);
                }
            }
            Self::AnonymousCallable(_) | Self::DeclaredCallable(_) => {}
        }
    }
}

fn visit_call_operands(call: &MirCall, visit: &mut impl FnMut(&MirOperand)) {
    if let MirCallTarget::Indirect { callee, .. } = call.target() {
        visit_operand(callee, visit);
    }

    for argument in call.arguments() {
        visit_operand(argument.value(), visit);
    }
}

fn visit_async_operands(operation: &MirAsyncOperation, visit: &mut impl FnMut(&MirOperand)) {
    match operation {
        MirAsyncOperation::CreateFrame { initializer, .. } => match initializer {
            MirFrameInitializer::Callable(call) => visit_call_operands(call, visit),
            MirFrameInitializer::TaskObservation { task, .. } => visit_operand(task, visit),
        },
        MirAsyncOperation::MoveInactiveFrame {
            source,
            destination,
            ..
        } => {
            visit_place_operands(source, visit);
            visit_place_operands(destination, visit);
        }
        MirAsyncOperation::ComposeAwaitedFrame { frame, .. } => visit_operand(frame, visit),
        MirAsyncOperation::StartTask { value, .. } => visit_operand(value, visit),
        MirAsyncOperation::DestroyTerminalTask { task } => visit_operand(task, visit),
        MirAsyncOperation::RequestTaskCancellation { task, .. }
        | MirAsyncOperation::ResolveTask { task, .. } => visit_place_operands(task, visit),
        MirAsyncOperation::PublishTerminalState { state, .. } => {
            for operand in state.operands() {
                visit_operand(operand, visit);
            }
        }
        MirAsyncOperation::TransferCleanupIncident {
            incident, report, ..
        } => {
            visit_place_operands(incident, visit);
            visit_place_operands(report, visit);
        }
        MirAsyncOperation::ResumeFrame { .. }
        | MirAsyncOperation::CommitAwaitedCompletion { .. }
        | MirAsyncOperation::ObserveFrameCancellation
        | MirAsyncOperation::ObserveCurrentRunCancellation { .. } => {}
        MirAsyncOperation::BroadcastInactiveFrame { frame, .. }
        | MirAsyncOperation::ResolveInactiveFrame { frame, .. }
        | MirAsyncOperation::QuiesceInactiveFrame { frame, .. }
        | MirAsyncOperation::DestroyInactiveFrame { frame, .. } => {
            visit_operand(frame, visit);
        }
    }
}

impl MirPlace {
    /// Visits operands used to select this place's projections, in evaluation order.
    pub fn for_each_operand(&self, mut visit: impl FnMut(&MirOperand)) {
        visit_place_operands(self, &mut visit);
    }
}

impl MirOperand {
    /// Visits nested selectors before this operand, in evaluation order.
    pub fn for_each_operand(&self, mut visit: impl FnMut(&MirOperand)) {
        visit_operand(self, &mut visit);
    }
}

impl MirTaskTerminalState {
    /// Iterates the owned payload and report supplied to terminal publication.
    pub fn operands(&self) -> impl Iterator<Item = &MirOperand> {
        let (value, report) = match self {
            Self::Completed { value, report } => (value, report.as_ref()),
            Self::Cancelled(report) | Self::Panicked(report) => (report, None),
        };

        std::iter::once(value).chain(report)
    }

    pub(crate) fn operands_mut(&mut self) -> impl Iterator<Item = &mut MirOperand> {
        let (value, report) = match self {
            Self::Completed { value, report } => (value, report.as_mut()),
            Self::Cancelled(report) | Self::Panicked(report) => (report, None),
        };

        std::iter::once(value).chain(report)
    }
}

impl MirTerminatorKind {
    /// Visits inputs evaluated before successor selection, excluding edge arguments.
    pub fn for_each_input(&self, mut visit: impl FnMut(&MirOperand)) {
        match self {
            Self::Branch { condition, .. } => visit_operand(condition, &mut visit),
            Self::PatternBranch { subject, .. } => visit_operand(subject, &mut visit),
            Self::Switch { discriminant, .. } => visit_operand(discriminant, &mut visit),
            Self::InlineAssembly(assembly) => visit_operand(assembly.inputs(), &mut visit),
            Self::Return { value, report } => {
                for operand in value.iter().chain(report) {
                    visit_operand(operand, &mut visit);
                }
            }
            Self::Suspend { payload, .. } => {
                if let Some(payload) = payload {
                    visit_operand(payload, &mut visit);
                }
            }
            Self::ForwardRunResult { result, .. } => visit_operand(result, &mut visit),
            Self::TakeCallReport { report, .. } => visit_place_operands(report, &mut visit),
            Self::Panic { report, .. }
            | Self::PropagatePanic { report, .. }
            | Self::PropagateCancellation { report, .. } => visit_operand(report, &mut visit),
            Self::RangeIterate { cursor, .. } => visit_place_operands(cursor, &mut visit),
            Self::CheckCallOutcome {
                panicked,
                cancelled,
                completed_report,
                ..
            } => {
                for report in [
                    Some(panicked.report()),
                    Some(cancelled.report()),
                    completed_report.as_ref(),
                ]
                .into_iter()
                .flatten()
                {
                    visit_place_operands(report, &mut visit);
                }
            }
            Self::Goto(_)
            | Self::Unreachable
            | Self::BeginCleanup(_)
            | Self::ContinueCleanup(_)
            | Self::CancelCurrentRun { .. } => {}
        }
    }
}

fn visit_operand(operand: &MirOperand, visit: &mut impl FnMut(&MirOperand)) {
    if let MirOperand::Copy(place) | MirOperand::Move(place) = operand {
        visit_place_operands(place, visit);
    }

    visit(operand);
}

fn visit_place_operands(place: &MirPlace, visit: &mut impl FnMut(&MirOperand)) {
    for projection in place.projections() {
        match projection.kind() {
            MirProjectionKind::Index(operand) => visit_operand(operand, visit),
            MirProjectionKind::Slice { start, end } => {
                for operand in start.iter().chain(end) {
                    visit_operand(operand, visit);
                }
            }
            MirProjectionKind::Dereference
            | MirProjectionKind::Field(_)
            | MirProjectionKind::TupleField(_)
            | MirProjectionKind::ElementFromStart(_)
            | MirProjectionKind::ElementFromEnd(_)
            | MirProjectionKind::Variant(_)
            | MirProjectionKind::ActiveUnionPayloadField { .. }
            | MirProjectionKind::ActiveUnionPayloadElement { .. }
            | MirProjectionKind::NullableValue
            | MirProjectionKind::OwnedStorage => {}
        }
    }
}

/// Visits every storage retained by an operation, including destinations and projection operands.
pub fn for_each_operation_storage(
    operation: &MirOperationKind,
    mut visit: impl FnMut(MirStorageId),
) {
    operation.for_each_operand(|operand| visit_operand_root(operand, &mut visit));

    if let Some(collection) = operation.cleanup_collection() {
        for place in collection.places() {
            visit(place.storage());
        }

        if let Some(retention) = collection.retention() {
            for storage in retention.initialized_storages() {
                visit(*storage);
            }
        }
    }

    match operation {
        MirOperationKind::TakeIncomingReport { destination, .. }
        | MirOperationKind::Store { destination, .. }
        | MirOperationKind::Borrow {
            place: destination, ..
        }
        | MirOperationKind::Quiesce {
            place: destination, ..
        }
        | MirOperationKind::ReleaseBuffer {
            place: destination, ..
        }
        | MirOperationKind::Destroy {
            place: destination, ..
        }
        | MirOperationKind::Cleanup {
            place: destination, ..
        }
        | MirOperationKind::Host(MirHostOperation::MaterializeStatic { place: destination }) => {
            visit(destination.storage())
        }
        MirOperationKind::Async(MirAsyncOperation::MoveInactiveFrame {
            source,
            destination,
            ..
        })
        | MirOperationKind::SuppressReport {
            report: destination,
            incident: source,
            ..
        } => {
            visit(source.storage());
            visit(destination.storage());
        }
        MirOperationKind::Async(MirAsyncOperation::ResumeFrame { storage, .. }) => visit(*storage),
        MirOperationKind::Async(MirAsyncOperation::ComposeAwaitedFrame { composition, .. }) => {
            if let Some(completion) = composition.completion() {
                visit(completion);
            }
        }
        MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion {
            completion, ..
        }) => {
            if let Some(completion) = completion {
                visit(*completion);
            }
        }
        MirOperationKind::Async(MirAsyncOperation::TransferCleanupIncident {
            incident,
            report,
            ..
        }) => {
            visit(incident.storage());
            visit(report.storage());
        }
        MirOperationKind::Async(
            MirAsyncOperation::ResolveTask { task: incident, .. }
            | MirAsyncOperation::RequestTaskCancellation { task: incident, .. },
        ) => {
            visit(incident.storage());
        }
        MirOperationKind::TraitView { .. }
        | MirOperationKind::TraitViewMethod { .. }
        | MirOperationKind::Unary { .. }
        | MirOperationKind::Binary { .. }
        | MirOperationKind::Convert { .. }
        | MirOperationKind::NumericConversion { .. }
        | MirOperationKind::Aggregate(_)
        | MirOperationKind::Construct(_)
        | MirOperationKind::NullableQuery(_)
        | MirOperationKind::PatternProjection { .. }
        | MirOperationKind::Call(_)
        | MirOperationKind::Memory(_)
        | MirOperationKind::Text(_)
        | MirOperationKind::PanicReport(_)
        | MirOperationKind::Async(_)
        | MirOperationKind::Host(_)
        | MirOperationKind::AnonymousCallable(_)
        | MirOperationKind::DeclaredCallable(_)
        | MirOperationKind::AdmitOutgoing { .. }
        | MirOperationKind::DischargeOutgoing { .. } => {}
    }
}

/// Visits every storage retained by a terminator and its outgoing edge arguments.
pub fn for_each_terminator_storage(
    terminator: &MirTerminatorKind,
    mut visit: impl FnMut(MirStorageId),
) {
    terminator.for_each_input(|operand| visit_operand_root(operand, &mut visit));

    match terminator {
        MirTerminatorKind::Goto(edge) => visit_edge_storage(edge, &mut visit),
        MirTerminatorKind::Branch {
            then_edge,
            else_edge,
            ..
        }
        | MirTerminatorKind::PatternBranch {
            matched: then_edge,
            unmatched: else_edge,
            ..
        } => {
            visit_edge_storage(then_edge, &mut visit);
            visit_edge_storage(else_edge, &mut visit);
        }
        MirTerminatorKind::RangeIterate {
            cursor, exhausted, ..
        } => {
            visit(cursor.storage());
            visit_edge_storage(exhausted, &mut visit);
        }
        MirTerminatorKind::Switch {
            cases, otherwise, ..
        } => {
            for case in cases.iter() {
                visit_edge_storage(case.edge(), &mut visit);
            }

            visit_edge_storage(otherwise, &mut visit);
        }
        MirTerminatorKind::Suspend {
            resume,
            cancellation,
            ..
        } => {
            visit_edge_storage(resume, &mut visit);
            visit_edge_storage(cancellation.edge(), &mut visit);
        }
        MirTerminatorKind::ForwardRunResult { edges, .. } => {
            visit_edge_storage(edges.completed(), &mut visit);
            visit_edge_storage(edges.panicked().edge(), &mut visit);
            visit_edge_storage(edges.cancelled().edge(), &mut visit);
        }
        MirTerminatorKind::TakeCallReport { completed, report } => {
            visit_edge_storage(completed, &mut visit);
            visit(report.storage());
        }
        MirTerminatorKind::CheckCallOutcome {
            completed,
            panicked,
            cancelled,
            completed_report,
        } => {
            visit_edge_storage(completed, &mut visit);

            if let Some(report) = completed_report {
                visit(report.storage());
            }

            visit(panicked.report().storage());
            visit(cancelled.report().storage());
        }
        MirTerminatorKind::BeginCleanup(cleanup)
        | MirTerminatorKind::ContinueCleanup(cleanup)
        | MirTerminatorKind::Panic { cleanup, .. }
        | MirTerminatorKind::CancelCurrentRun { cleanup } => {
            visit_edge_storage(cleanup.edge(), &mut visit);
        }
        MirTerminatorKind::InlineAssembly(_)
        | MirTerminatorKind::Return { .. }
        | MirTerminatorKind::Unreachable
        | MirTerminatorKind::PropagatePanic { .. }
        | MirTerminatorKind::PropagateCancellation { .. } => {}
    }
}

fn visit_edge_storage(edge: &MirEdge, visit: &mut impl FnMut(MirStorageId)) {
    for argument in edge.arguments() {
        argument.for_each_operand(|operand| visit_operand_root(operand, visit));
    }
}

fn visit_operand_root(operand: &MirOperand, visit: &mut impl FnMut(MirStorageId)) {
    if let MirOperand::Copy(place) | MirOperand::Move(place) = operand {
        visit(place.storage());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn terminator_inputs_do_not_visit_unselected_edge_arguments() {
        use crate::{
            MirBlockId, MirEdge, MirOperand, MirPlace, MirStorageId, MirTerminatorKind, MirUnitId,
        };

        let unit = MirUnitId::new(9);
        let ty = crate::test_support::test_type();
        let condition = MirOperand::Copy(MirPlace::new(MirStorageId::from_slot(unit, 0), [], ty));
        let moved = MirOperand::Move(MirPlace::new(MirStorageId::from_slot(unit, 1), [], ty));

        let terminator = MirTerminatorKind::Branch {
            condition: condition.clone(),
            then_edge: MirEdge::new(MirBlockId::from_slot(unit, 1), [moved]),
            else_edge: MirEdge::new(MirBlockId::from_slot(unit, 2), []),
        };

        let mut inputs = Vec::new();

        terminator.for_each_input(|input| inputs.push(input.clone()));
        assert_eq!(inputs, [condition]);
    }

    #[test]
    fn call_failure_report_storage_includes_projection_selectors() {
        use crate::{
            MirBlockId, MirCallFailureEdge, MirEdge, MirOperand, MirPlace, MirProjection,
            MirProjectionKind, MirStorageId, MirTerminatorKind, MirUnitId,
        };

        let unit = MirUnitId::new(9);
        let ty = crate::test_support::test_type();
        let root = MirStorageId::from_slot(unit, 0);
        let selector = MirStorageId::from_slot(unit, 1);

        let report = MirPlace::new(
            root,
            [MirProjection::new(
                MirProjectionKind::Index(MirOperand::Copy(MirPlace::new(selector, [], ty))),
                ty,
                ty,
            )],
            ty,
        );

        let terminator = MirTerminatorKind::CheckCallOutcome {
            completed: MirEdge::new(MirBlockId::from_slot(unit, 1), []),
            panicked: MirCallFailureEdge::new(MirBlockId::from_slot(unit, 2), report.clone()),
            cancelled: MirCallFailureEdge::new(MirBlockId::from_slot(unit, 3), report),
            completed_report: None,
        };

        let mut storages = Vec::new();

        super::for_each_terminator_storage(&terminator, |storage| storages.push(storage));

        assert_eq!(storages, [selector, selector, root, root]);
    }

    #[test]
    fn operand_walk_includes_nested_selectors_before_the_consuming_input() {
        use crate::{
            MirOperand, MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirStorageId,
            MirStoreKind, MirUnitId,
        };

        let ty = crate::test_support::test_type();
        let unit = MirUnitId::new(9);
        let selector = MirOperand::Move(MirPlace::new(MirStorageId::from_slot(unit, 0), [], ty));

        let destination = MirPlace::new(
            MirStorageId::from_slot(unit, 1),
            [MirProjection::new(
                MirProjectionKind::Index(selector.clone()),
                ty,
                ty,
            )],
            ty,
        );

        let value = MirOperand::Move(MirPlace::new(MirStorageId::from_slot(unit, 2), [], ty));

        let operation = MirOperationKind::Store {
            kind: MirStoreKind::Initialize,
            destination,
            value: value.clone(),
        };

        let mut visited = Vec::new();

        operation.for_each_operand(|operand| visited.push(operand.clone()));

        assert_eq!(visited, [selector.clone(), value]);

        let report = crate::MirPlace::new(
            crate::MirStorageId::from_slot(unit, 3),
            [crate::MirProjection::new(
                crate::MirProjectionKind::Index(selector.clone()),
                ty,
                ty,
            )],
            ty,
        );

        let terminator = crate::MirTerminatorKind::CheckCallOutcome {
            completed: crate::MirEdge::new(crate::MirBlockId::from_slot(unit, 0), []),
            panicked: crate::MirCallFailureEdge::new(
                crate::MirBlockId::from_slot(unit, 1),
                report.clone(),
            ),
            cancelled: crate::MirCallFailureEdge::new(
                crate::MirBlockId::from_slot(unit, 2),
                report.clone(),
            ),
            completed_report: Some(report.clone()),
        };

        visited.clear();
        terminator.for_each_input(|operand| visited.push(operand.clone()));

        assert_eq!(
            visited,
            [selector.clone(), selector.clone(), selector.clone()]
        );

        let edge = crate::MirTerminatorKind::Goto(crate::MirEdge::new(
            crate::MirBlockId::from_slot(unit, 0),
            [crate::MirOperand::Copy(report)],
        ));

        let mut storages = Vec::new();

        super::for_each_terminator_storage(&edge, |storage| storages.push(storage));

        assert_eq!(
            storages,
            [
                crate::MirStorageId::from_slot(unit, 0),
                crate::MirStorageId::from_slot(unit, 3)
            ]
        );
    }

    #[test]
    fn operand_walk_retains_terminal_state_ownership_transfers() {
        use crate::{
            MirAsyncOperation, MirOperand, MirOperationKind, MirPlace, MirRuntimeReference,
            MirStorageId, MirTaskTerminalState, MirUnitId,
        };

        use bray_runtime_interface::{RuntimeAbiRole, RuntimeAbiVersion};

        let ty = crate::test_support::test_type();

        let value = MirOperand::Move(MirPlace::new(
            MirStorageId::from_slot(MirUnitId::new(10), 0),
            [],
            ty,
        ));

        let operation = MirOperationKind::Async(MirAsyncOperation::PublishTerminalState {
            state: MirTaskTerminalState::Completed {
                value: value.clone(),
                report: None,
            },
            runtime: MirRuntimeReference::new(
                RuntimeAbiRole::TerminalPublication,
                RuntimeAbiVersion::new(1, 0),
            ),
        });

        let mut visited = Vec::new();

        operation.for_each_operand(|operand| visited.push(operand.clone()));

        assert_eq!(visited, [value]);
    }

    use bray_testing::test_bound_unit;

    use super::{MirVisitControl, MirVisitor, walk_mir_unit};
    use crate::{
        MirBlock, MirBlockId, MirBlockKind, MirEdge, MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
        MirUnitKind,
    };

    #[test]
    fn walkers_visit_blocks_and_terminators_in_construction_order() {
        let bound = test_bound_unit(4);
        let source = MirSourceAnchor::from(bound.key().source());
        let target = crate::test_support::test_target();

        let mut builder =
            MirUnitBuilder::for_bound(
                bray_mir_construction::MirConstructionCapability::obtain(),
                bound.identity(),
                MirUnitKind::Synchronous,
                target,
            );

        let [last, entry, middle] = std::array::from_fn(|_| {
            builder.push_block(source.clone(), MirBlockKind::Ordinary)
                .expect("test MIR block is valid")
        });

        for (block, next) in [(entry, middle), (middle, last)] {
            builder.set_terminator(
                block,
                source.clone(),
                MirTerminatorKind::Goto(MirEdge::new(next, [])),
            );
        }

        builder.set_terminator(
            last,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        let unit = builder.finish(entry);
        let mut visitor = BlockVisitor::default();

        assert!(unit.is_valid());
        walk_mir_unit(&unit, &mut visitor);

        assert_eq!(visitor.blocks, [last, entry, middle]);
        assert_eq!(visitor.terminators, [last, entry, middle]);
    }

    #[derive(Default)]
    struct BlockVisitor {
        blocks: Vec<MirBlockId>,
        terminators: Vec<MirBlockId>,
    }

    impl MirVisitor for BlockVisitor {
        fn visit_block(&mut self, id: MirBlockId, _block: &MirBlock) -> MirVisitControl {
            self.blocks.push(id);

            MirVisitControl::Continue
        }

        fn visit_terminator(
            &mut self,
            block: MirBlockId,
            _terminator: &crate::MirTerminator,
        ) -> MirVisitControl {
            self.terminators.push(block);

            MirVisitControl::Continue
        }
    }

}
