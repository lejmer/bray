use bray_runtime_interface::{ProtectedAsyncFrameId, ProtectedFrameAbiVersions, RuntimeAbiRole};
use bray_symbols::{SymbolId, TypeId, UnionPayloadFieldSymbolId, UnionVariantSymbolId};
use bray_testing::test_bound_unit;

use super::{
    MirCleanupPlan, MirCleanupScalars, MirDropFlag, MirDropFlagStep, MirElementEnds, MirEndAction, MirExitCleanup,
    MirMatchedEnds, MirValueEnd, elaborate_cleanup, merge::merge_blocks,
};
use crate::test_support::{test_constant_value, test_other_type, test_target, test_type};
use crate::{
    MirAsyncOperation, MirBlockId, MirBlockKind, MirCallReportEdge, MirCleanupCollection, MirCleanupEdge,
    MirCleanupPhase, MirEdge, MirFrameDescriptor, MirFrameReference, MirFrameRetention, MirFrameState, MirFrameStateId,
    MirImmediateValue, MirOperand, MirOperationId, MirOperationKind, MirPatternPredicate, MirPlace, MirProjectionKind,
    MirRuntimeReference, MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
    MirUnitKind,
};

struct Body {
    builder: MirUnitBuilder,
    source: MirSourceAnchor,
    ty: TypeId,
    flag_type: TypeId,
}

impl Body {
    fn new() -> Self {
        Self::of_kind(MirUnitKind::Synchronous)
    }

    fn of_kind(kind: MirUnitKind) -> Self {
        let bound = test_bound_unit(51);

        Self {
            builder: MirUnitBuilder::for_bound(
                bray_mir_construction::MirConstructionCapability::obtain(),
                bound.identity(),
                kind,
                test_target(),
            ),
            source: MirSourceAnchor::from(bound.key().source()),
            ty: test_type(),
            flag_type: test_other_type(),
        }
    }

    fn storage(&mut self, kind: MirStorageKind) -> MirPlace {
        let storage = self
            .builder
            .push_storage(self.source.clone(), kind, self.ty)
            .expect("storage fits");

        MirPlace::new(storage, [], self.ty)
    }

    fn block(&mut self) -> MirBlockId {
        self.builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .expect("block fits")
    }

    fn push(&mut self, block: MirBlockId, kind: MirOperationKind) -> MirOperationId {
        self.builder
            .push_operation(block, self.source.clone(), kind, None)
            .expect("operation fits")
            .operation()
    }

    fn store(&mut self, block: MirBlockId, destination: &MirPlace, value: MirOperand) {
        let kind = MirStoreKind::Initialize;

        self.push(block, MirOperationKind::Store { kind, destination: destination.clone(), value });
    }

    fn candidate(&mut self, block: MirBlockId, phase: MirCleanupPhase, owner: &MirPlace) -> MirOperationId {
        let candidate = self.push(
            block,
            MirOperationKind::Cleanup { phase, place: owner.clone(), collection: None },
        );

        self.builder.mark_cleanup_candidate(block, crate::MirCleanupExit::Successful);

        candidate
    }

    fn end(&mut self, block: MirBlockId, kind: MirTerminatorKind) {
        self.builder.set_terminator(block, self.source.clone(), kind);
    }
}

const RETURN: MirTerminatorKind = MirTerminatorKind::Return { value: None, report: None };

fn goto(target: MirBlockId) -> MirTerminatorKind {
    MirTerminatorKind::Goto(MirEdge::new(target, []))
}

/// Elaborates a body and returns it with the place of its one drop flag.
fn elaborate(body: Body, entry: MirBlockId, plan: &MirCleanupPlan) -> (MirUnit, MirUnit, MirPlace) {
    let unit = body.builder.finish(entry);

    unit.validate().expect("the test body is valid");

    let capability = bray_mir_construction::MirConstructionCapability::obtain();
    let length = MirOperand::Constant { value: test_constant_value(), ty: body.ty };

    let scalars = MirCleanupScalars {
        flag: body.flag_type,
        zero: length.clone(),
        one: length,
    };

    let reach_target = |builder: &mut MirUnitBuilder, block: MirBlockId, source: &MirSourceAnchor, owner: &MirPlace| {
        let pointer = builder.push_storage(source.clone(), MirStorageKind::Temporary, owner.ty())?;
        let pointer = MirPlace::new(pointer, [], owner.ty());

        let store = MirOperationKind::Store {
            kind: MirStoreKind::Initialize,
            destination: pointer.clone(),
            value: MirOperand::Copy(owner.project(MirProjectionKind::OwnedStorage, owner.ty())),
        };

        builder.push_operation(block, source.clone(), store, None)?;

        Ok(pointer.project(MirProjectionKind::Dereference, owner.ty()))
    };

    let elaborated =
        elaborate_cleanup(capability, &unit, plan, &scalars, &reach_target, None).expect("the elaborated body fits");

    // Interface encoding and reconstruction rebuild each block from the unit's operation order.
    for (block, data) in elaborated.blocks_with_ids() {
        assert!(
            data.operations().is_sorted(),
            "{block:?} lists its operations in the unit's order: {:?}",
            data.operations()
        );
    }

    let (flag, _) = elaborated.storages_with_ids().last().expect("the flag is a new storage");

    (unit, elaborated, MirPlace::new(flag, [], body.flag_type))
}

/// Returns the kinds of a block's effects and its terminator.
fn block(unit: &MirUnit, block: MirBlockId) -> (Vec<MirOperationKind>, MirTerminatorKind) {
    let data = unit.block(block).expect("the block belongs to the body");

    let operations = data
        .operations()
        .iter()
        .map(|operation| unit.operation(*operation).expect("a listed operation exists").kind().clone())
        .collect();

    (operations, data.terminator().kind().clone())
}

fn flag_store(flag: &MirPlace, set: bool, kind: MirStoreKind) -> MirOperationKind {
    MirOperationKind::Store {
        kind,
        destination: flag.clone(),
        value: MirOperand::Immediate {
            value: MirImmediateValue::Boolean(set),
            ty: flag.ty(),
        },
    }
}

fn successor(terminator: &MirTerminatorKind) -> MirBlockId {
    let MirTerminatorKind::Goto(edge) = terminator else {
        panic!("expected a goto, found {terminator:?}");
    };

    edge.target()
}

#[test]
fn an_exit_ends_its_values_in_order_and_runs_a_flagged_end_only_while_its_flag_is_set() {
    let mut body = Body::new();
    let parameter = body.storage(MirStorageKind::Parameter(0));

    let [kept, maybe, sink] = [
        body.storage(MirStorageKind::Local),
        body.storage(MirStorageKind::Local),
        body.storage(MirStorageKind::Temporary),
    ];

    let [entry, moving, exit] = [body.block(), body.block(), body.block()];

    body.store(entry, &kept, MirOperand::Copy(parameter.clone()));
    body.store(entry, &maybe, MirOperand::Copy(parameter.clone()));

    body.end(
        entry,
        MirTerminatorKind::Branch {
            condition: MirOperand::Copy(parameter),
            then_edge: MirEdge::new(moving, []),
            else_edge: MirEdge::new(exit, []),
        },
    );

    body.store(moving, &sink, MirOperand::Move(maybe.clone()));
    body.end(moving, goto(exit));

    let phase = MirCleanupPhase::LifecycleResolution;

    let candidates = [
        body.candidate(exit, phase, &kept),
        body.candidate(exit, phase, &maybe),
    ];

    body.end(exit, RETURN);

    let plan = MirCleanupPlan::new(
        [MirExitCleanup::new(
            candidates,
            [
                MirValueEnd::new(maybe.clone(), Some(0), MirEndAction::Cleanup),
                MirValueEnd::new(kept.clone(), None, MirEndAction::Destroy),
            ],
        )],
        [MirDropFlag::new(maybe.storage(), [])],
    );

    let (_, elaborated, flag) = elaborate(body, entry, &plan);

    let (operations, _) = block(&elaborated, entry);

    // The flag starts clear, the store to `maybe` sets it, and the move out of `maybe` clears it.
    assert_eq!(operations.len(), 4);
    assert_eq!(operations[0], flag_store(&flag, false, MirStoreKind::Initialize));
    assert_eq!(operations[3], flag_store(&flag, true, MirStoreKind::Assign));
    assert_eq!(block(&elaborated, moving).0[0], flag_store(&flag, false, MirStoreKind::Assign));

    let (operations, terminator) = block(&elaborated, exit);

    let MirTerminatorKind::Branch { condition, then_edge, else_edge } = terminator else {
        panic!("the flagged end is guarded, found {terminator:?}");
    };

    assert!(operations.is_empty());
    assert_eq!(condition, MirOperand::Copy(flag.clone()));

    let (operations, terminator) = block(&elaborated, then_edge.target());

    assert_eq!(
        operations,
        [
            flag_store(&flag, false, MirStoreKind::Assign),
            MirOperationKind::Cleanup { phase, place: maybe, collection: None },
        ]
    );

    assert_eq!(successor(&terminator), else_edge.target());

    let (operations, terminator) = block(&elaborated, else_edge.target());

    assert_eq!(
        operations,
        [MirOperationKind::Destroy { collection: None, place: kept, abandoned: None }]
    );

    assert_eq!(block(&elaborated, successor(&terminator)), (Vec::new(), RETURN));
}

#[test]
fn a_cleanup_that_can_suspend_follows_the_stores_of_its_block() {
    let frame = ProtectedAsyncFrameId::new([51; 32]);
    let mut body = Body::of_kind(MirUnitKind::ProtectedAsyncFrame(frame));
    let parameter = body.storage(MirStorageKind::Parameter(0));

    let [owner, sink, state] = [
        body.storage(MirStorageKind::Local),
        body.storage(MirStorageKind::Temporary),
        body.storage(MirStorageKind::Temporary),
    ];

    let [entry, ending, broadcast] = [body.block(), body.block(), body.block()];

    body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
    body.end(entry, goto(ending));

    let retention = MirFrameRetention::new(broadcast, []);

    let collection =
        MirCleanupCollection::new(state, sink.clone()).with_retention(Some(std::sync::Arc::new(retention)));

    let cleanup = MirOperationKind::Destroy {
        place: owner.clone(),
        collection: Some(Box::new(collection)),
        abandoned: None,
    };

    body.push(ending, cleanup.clone());
    body.end(ending, RETURN);
    body.end(broadcast, RETURN);

    let abi = body.builder.target().runtime_abi();
    let first = MirFrameState::new(MirFrameStateId::new(0), entry, MirFrameRetention::new(broadcast, []));

    let descriptor =
        MirFrameDescriptor::new(frame, abi, ProtectedFrameAbiVersions::uniform(abi), body.ty, None, [first])
            .expect("the frame fits");

    body.builder.set_frame_descriptor(descriptor);

    let plan = MirCleanupPlan::new([], [MirDropFlag::new(owner.storage(), [])]);

    let (_, elaborated, flag) = elaborate(body, entry, &plan);

    // The broadcast may run while the owner's end is suspended, and must no longer find the owner there.
    assert_eq!(
        block(&elaborated, ending).0,
        [flag_store(&flag, false, MirStoreKind::Assign), cleanup]
    );
}

#[test]
fn an_elaborated_body_keeps_its_blocks_through_reconstruction() {
    let mut body = Body::new();
    let parameter = body.storage(MirStorageKind::Parameter(0));

    let [owner, sink] = [
        body.storage(MirStorageKind::Local),
        body.storage(MirStorageKind::Temporary),
    ];

    let [entry, moving, exit] = [body.block(), body.block(), body.block()];

    body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
    body.store(entry, &sink, MirOperand::Copy(parameter.clone()));

    body.end(
        entry,
        MirTerminatorKind::Branch {
            condition: MirOperand::Copy(parameter),
            then_edge: MirEdge::new(moving, []),
            else_edge: MirEdge::new(exit, []),
        },
    );

    body.store(moving, &sink, MirOperand::Move(owner.clone()));
    body.end(moving, goto(exit));

    let candidate = body.candidate(exit, MirCleanupPhase::LifecycleResolution, &owner);

    body.end(exit, RETURN);

    let plan = MirCleanupPlan::new(
        [MirExitCleanup::new(
            [candidate],
            [MirValueEnd::new(
                owner.clone(),
                Some(0),
                MirEndAction::Cleanup,
            )],
        )],
        [MirDropFlag::new(owner.storage(), [])],
    );

    let (_, elaborated, _) = elaborate(body, entry, &plan);

    let capability = bray_mir_construction::MirConstructionCapability::obtain();

    let (reconstructed, mappings) =
        crate::reconstruct_reachable(capability, &elaborated).expect("the reconstructed body fits");

    for (id, _) in elaborated.blocks_with_ids() {
        let mapped = mappings.block(id).expect("every elaborated block is reachable");

        assert_eq!(block(&reconstructed, mapped), block(&elaborated, id));
    }
}

#[test]
fn a_move_on_one_branch_edge_clears_the_flag_where_that_edge_arrives() {
    let mut body = Body::new();
    let parameter = body.storage(MirStorageKind::Parameter(0));

    let [owner, gone] = [
        body.storage(MirStorageKind::Local),
        body.storage(MirStorageKind::Local),
    ];

    let [entry, moving, staying, exit] = [body.block(), body.block(), body.block(), body.block()];

    let moved = body
        .builder
        .push_block_parameter(moving, body.source.clone(), body.ty)
        .expect("parameter fits");

    body.store(entry, &owner, MirOperand::Copy(parameter.clone()));

    body.end(
        entry,
        MirTerminatorKind::Branch {
            condition: MirOperand::Copy(parameter),
            then_edge: MirEdge::new(moving, [MirOperand::Move(owner.clone())]),
            else_edge: MirEdge::new(staying, []),
        },
    );

    body.store(moving, &gone, MirOperand::Value(moved));
    body.end(moving, goto(exit));
    body.end(staying, goto(exit));

    let phase = MirCleanupPhase::LifecycleResolution;

    let candidates = [
        body.candidate(exit, phase, &owner),
        body.candidate(exit, phase, &gone),
    ];

    body.end(exit, RETURN);

    let plan = MirCleanupPlan::new(
        [MirExitCleanup::new(
            candidates,
            [MirValueEnd::new(
                owner.clone(),
                Some(0),
                MirEndAction::Cleanup,
            )],
        )],
        [MirDropFlag::new(owner.storage(), [])],
    );

    let (unit, elaborated, flag) = elaborate(body, entry, &plan);

    assert_eq!(block(&elaborated, moving).0[0], flag_store(&flag, false, MirStoreKind::Assign));
    assert!(block(&elaborated, staying).0.is_empty());

    assert_eq!(
        elaborated.operations().len(),
        unit.operations().len() - candidates.len() + 5,
        "two candidates become one end, and the flag gets four stores"
    );
}

#[test]
fn a_flagged_task_cancellation_keeps_its_phase_and_its_flag() {
    let mut body = Body::new();
    let parameter = body.storage(MirStorageKind::Parameter(0));

    let [owner, sink] = [
        body.storage(MirStorageKind::Local),
        body.storage(MirStorageKind::Temporary),
    ];

    let [entry, moving, exit] = [body.block(), body.block(), body.block()];

    let broadcast = body
        .builder
        .push_block(body.source.clone(), MirBlockKind::CleanupBroadcast)
        .expect("fits");

    let resolution = body
        .builder
        .push_block(body.source.clone(), MirBlockKind::LifecycleResolution)
        .expect("fits");

    body.store(entry, &owner, MirOperand::Copy(parameter.clone()));

    body.end(
        entry,
        MirTerminatorKind::Branch {
            condition: MirOperand::Copy(parameter),
            then_edge: MirEdge::new(moving, []),
            else_edge: MirEdge::new(exit, []),
        },
    );

    body.store(moving, &sink, MirOperand::Move(owner.clone()));
    body.end(moving, goto(exit));

    let phase = MirCleanupPhase::TaskCancellation;

    body.end(
        exit,
        MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(phase, MirEdge::new(broadcast, []))),
    );

    let candidate = body.candidate(broadcast, phase, &owner);
    let lifecycle = MirCleanupPhase::LifecycleResolution;

    body.end(
        broadcast,
        MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(lifecycle, MirEdge::new(resolution, []))),
    );

    body.end(resolution, RETURN);

    let plan = MirCleanupPlan::new(
        [MirExitCleanup::new(
            [candidate],
            [MirValueEnd::new(
                owner.clone(),
                Some(0),
                MirEndAction::Cleanup,
            )],
        )],
        [MirDropFlag::new(owner.storage(), [])],
    );

    let (_, elaborated, flag) = elaborate(body, entry, &plan);

    let (_, terminator) = block(&elaborated, broadcast);

    let MirTerminatorKind::Branch { then_edge, .. } = terminator else {
        panic!("the flagged cancellation is guarded, found {terminator:?}");
    };

    assert_eq!(
        block(&elaborated, then_edge.target()).0,
        [MirOperationKind::Cleanup { phase, place: owner, collection: None }],
        "task cancellation leaves the flag to the lifecycle resolution that ends the value"
    );

    let (operations, _) = block(&elaborated, entry);

    assert_eq!(operations[0], flag_store(&flag, false, MirStoreKind::Initialize));
    assert_eq!(operations[2], flag_store(&flag, true, MirStoreKind::Assign));
}

#[test]
fn an_array_ends_each_element_behind_the_flag_entry_that_follows_a_move_at_a_run_time_index() {
    let mut body = Body::new();
    let index = body.storage(MirStorageKind::Parameter(0));
    let initial = body.storage(MirStorageKind::Parameter(1));
    let array = body.storage(MirStorageKind::Local);
    let sink = body.storage(MirStorageKind::Local);
    let picked = array.project(MirProjectionKind::Index(MirOperand::Copy(index.clone())), body.ty);

    let [entry, exit] = [body.block(), body.block()];

    body.store(entry, &array, MirOperand::Copy(initial.clone()));
    body.store(entry, &sink, MirOperand::Move(picked));
    body.store(entry, &index, MirOperand::Copy(initial));
    body.end(entry, goto(exit));

    let candidate = body.candidate(exit, MirCleanupPhase::LifecycleResolution, &array);

    body.end(exit, RETURN);

    let element = MirPlace::new(array.storage(), [], body.ty);
    let each = MirValueEnd::new(element, Some(0), MirEndAction::Cleanup);

    let plan = MirCleanupPlan::new(
        [MirExitCleanup::new(
            [candidate],
            [MirValueEnd::new(
                array.clone(),
                None,
                MirEndAction::Elements(MirElementEnds::new(body.ty, body.ty, [each])),
            )],
        )],
        [MirDropFlag::new(
            array.storage(),
            [MirDropFlagStep::Element { flags: body.ty }],
        )],
    );

    let (unit, elaborated, _) = elaborate(body, entry, &plan);

    let (flag, _) = elaborated
        .storages_with_ids()
        .nth(unit.storages().len())
        .expect("the flag is the first new storage");

    let entry_of = |place: &MirPlace| match place.projections() {
        [projection] if place.storage() == flag => match projection.kind() {
            MirProjectionKind::Index(MirOperand::Copy(index)) => Some(index.storage()),
            _ => None,
        },
        _ => None,
    };

    // The move clears the entry of the element it moves, before the body changes the index.
    let (operations, _) = block(&elaborated, entry);

    assert!(matches!(
        operations.as_slice(),
        [
            ..,
            MirOperationKind::Store {
                destination,
                value: MirOperand::Immediate { value: MirImmediateValue::Boolean(false), .. },
                ..
            },
            MirOperationKind::Store { destination: moved, value: MirOperand::Move(_), .. },
            MirOperationKind::Store { destination: changed, .. },
        ] if entry_of(destination) == Some(index.storage()) && moved == &sink && changed == &index
    ));

    // The exit reads the array's length and runs a loop whose element end reads the entry the loop counter picks.
    let (operations, _) = block(&elaborated, exit);

    assert!(matches!(
        operations.as_slice(),
        [
            MirOperationKind::Borrow { place, .. },
            MirOperationKind::Memory(_),
            MirOperationKind::Store { .. }
        ] if place == &array
    ));

    let ended = elaborated
        .blocks_with_ids()
        .find_map(|(_, data)| match data.terminator().kind() {
            MirTerminatorKind::Branch {
                condition: MirOperand::Copy(condition), then_edge, ..
            } => entry_of(condition).map(|counter| (counter, then_edge.target())),
            _ => None,
        })
        .map(|(counter, action)| {
            let (operations, _) = block(&elaborated, action);

            (counter, operations)
        });

    let Some((counter, operations)) = ended else {
        panic!("an element's end reads its flag entry: {elaborated:?}");
    };

    let at_counter = |place: &MirPlace| {
        matches!(place.projections(), [projection]
            if matches!(projection.kind(), MirProjectionKind::Index(MirOperand::Copy(read)) if read.storage() == counter))
    };

    assert!(matches!(
        operations.as_slice(),
        [
            MirOperationKind::Store { destination, .. },
            MirOperationKind::Cleanup { place, .. }
        ] if entry_of(destination) == Some(counter) && place.storage() == array.storage() && at_counter(place)
    ));
}

#[test]
fn nothing_stands_between_an_operation_and_its_outcome_check_and_a_returned_input_sets_its_flag() {
    let mut body = Body::new();
    let owner = body.storage(MirStorageKind::Parameter(0));
    let report = body.storage(MirStorageKind::Temporary);

    let [entry, completed, panicked, cancelled] = [body.block(), body.block(), body.block(), body.block()];

    let abi = body.builder.target().runtime_abi();
    let runtime = |role| MirRuntimeReference::new(role, abi);

    let start = MirOperationKind::Async(MirAsyncOperation::StartTask {
        frame: MirFrameReference::Erased,
        value: MirOperand::Move(owner.clone()),
        allocation: runtime(RuntimeAbiRole::TaskAllocation),
        start: runtime(RuntimeAbiRole::TaskStart),
    });

    body.builder
        .push_operation(entry, body.source.clone(), start.clone(), Some(body.ty))
        .expect("operation fits");

    body.end(
        entry,
        MirTerminatorKind::CheckCallOutcome {
            completed: MirEdge::new(completed, []),
            panicked: MirCallReportEdge::new(MirEdge::new(panicked, []), report.clone()),
            cancelled: MirCallReportEdge::new(MirEdge::new(cancelled, []), report),
            reported: None,
            returned_input: Some(owner.storage()),
        },
    );

    for block in [completed, panicked, cancelled] {
        body.end(block, RETURN);
    }

    let plan = MirCleanupPlan::new([], [MirDropFlag::new(owner.storage(), [])]);

    let (_, elaborated, flag) = elaborate(body, entry, &plan);

    let (operations, _) = block(&elaborated, entry);

    assert_eq!(
        operations,
        [
            flag_store(&flag, true, MirStoreKind::Initialize),
            flag_store(&flag, false, MirStoreKind::Assign),
            start,
        ]
    );

    assert!(block(&elaborated, completed).0.is_empty());

    for failed in [panicked, cancelled] {
        assert_eq!(block(&elaborated, failed).0, [flag_store(&flag, true, MirStoreKind::Assign)]);
    }
}

#[test]
fn what_is_left_of_an_owned_target_ends_through_a_pointer_and_its_flag_follows_moves_behind_one() {
    let mut body = Body::new();
    let owner = body.storage(MirStorageKind::Parameter(0));
    let sink = body.storage(MirStorageKind::Local);
    let field = MirProjectionKind::TupleField(0);

    let pointer = body
        .builder
        .push_address_storage(
            body.source.clone(),
            body.ty,
            owner.project(MirProjectionKind::OwnedTarget, body.ty),
        )
        .expect("storage fits");

    let moved = MirPlace::new(pointer, [], body.ty)
        .project(MirProjectionKind::Dereference, body.ty)
        .project(field.clone(), body.ty);

    let entry = body.block();
    let exit = body.block();

    body.store(entry, &sink, MirOperand::Move(moved));
    body.end(entry, goto(exit));

    let candidate = body.candidate(exit, MirCleanupPhase::LifecycleResolution, &owner);

    body.end(exit, RETURN);

    let part = MirPlace::new(owner.storage(), [], body.ty).project(field.clone(), body.ty);

    let plan = MirCleanupPlan::new(
        [MirExitCleanup::new(
            [candidate],
            [
                MirValueEnd::new(
                    owner.clone(),
                    None,
                    MirEndAction::OwnedTarget(Box::new([MirValueEnd::new(part, Some(0), MirEndAction::Cleanup)])),
                ),
                MirValueEnd::new(owner.clone(), None, MirEndAction::ReleaseStorage),
            ],
        )],
        [MirDropFlag::new(
            owner.storage(),
            [MirProjectionKind::OwnedTarget, field.clone()].map(MirDropFlagStep::Part),
        )],
    );

    let (unit, elaborated, _) = elaborate(body, entry, &plan);

    let mut added = elaborated.storages_with_ids().skip(unit.storages().len());

    let (flag, flag_storage) = added.next().expect("the flag is the first new storage");

    let flag = MirPlace::new(flag, [], flag_storage.ty());

    let (reached, _) = added.next().expect("the exit makes a pointer to the target");

    let (operations, _) = block(&elaborated, entry);

    assert_eq!(
        operations[operations.len() - 2],
        flag_store(&flag, false, MirStoreKind::Assign),
        "the move behind the pointer clears the flag of the part it moved"
    );

    let (reach, terminator) = block(&elaborated, exit);

    assert!(
        matches!(reach.as_slice(), [MirOperationKind::Store { destination, .. }] if destination.storage() == reached)
    );

    let MirTerminatorKind::Branch { condition, then_edge, .. } = terminator else {
        panic!("the part's flag decides its end: {terminator:?}");
    };

    assert_eq!(condition, MirOperand::Copy(flag.clone()));

    let (operations, _) = block(&elaborated, then_edge.target());

    assert!(matches!(
        operations.as_slice(),
        [cleared, MirOperationKind::Cleanup { place, .. }]
            if cleared == &flag_store(&flag, false, MirStoreKind::Assign)
                && place.storage() == reached
                && matches!(place.projections(), [pointer, part]
                    if pointer.kind() == &MirProjectionKind::Dereference && part.kind() == &field)
    ));

    assert!(elaborated.operations().iter().any(
        |operation| matches!(operation.kind(), MirOperationKind::ReleaseOwnedStorage { place, .. } if place == &owner)
    ));
}

#[test]
fn a_matched_end_runs_its_ends_only_on_the_matched_edge_of_a_pattern_test() {
    let mut body = Body::new();
    let parameter = body.storage(MirStorageKind::Parameter(0));
    let owner = body.storage(MirStorageKind::Local);

    let variant = UnionVariantSymbolId::from_symbol_id(SymbolId::new(1));

    let member = owner.project(
        MirProjectionKind::ActiveUnionPayloadField {
            variant,
            field: UnionPayloadFieldSymbolId::from_symbol_id(SymbolId::new(2)),
        },
        body.ty,
    );

    let [entry, exit] = [body.block(), body.block()];

    body.store(entry, &owner, MirOperand::Copy(parameter));
    body.end(entry, goto(exit));

    let phase = MirCleanupPhase::LifecycleResolution;
    let candidate = body.candidate(exit, phase, &owner);

    body.end(exit, RETURN);

    let predicate = MirPatternPredicate::ActiveUnionVariant(variant);

    let plan = MirCleanupPlan::new(
        [MirExitCleanup::new(
            [candidate],
            [MirValueEnd::new(
                owner.clone(),
                None,
                MirEndAction::Matched(MirMatchedEnds::new(
                    predicate,
                    [MirValueEnd::new(
                        member.clone(),
                        None,
                        MirEndAction::Cleanup,
                    )],
                )),
            )],
        )],
        [],
    );

    let (_, elaborated, _) = elaborate(body, entry, &plan);

    let (operations, terminator) = block(&elaborated, exit);

    let MirTerminatorKind::PatternBranch { subject, predicate: tested, matched, unmatched } = terminator else {
        panic!("the ends wait for the pattern test, found {terminator:?}");
    };

    assert!(operations.is_empty());
    assert_eq!((subject, tested), (MirOperand::Copy(owner), predicate));

    let (operations, terminator) = block(&elaborated, matched.target());

    assert_eq!(
        operations,
        [MirOperationKind::Cleanup { phase, place: member, collection: None }]
    );

    // The member's end continues in its own block, which joins the unmatched edge.
    let (operations, terminator) = block(&elaborated, successor(&terminator));

    assert!(operations.is_empty());
    assert_eq!(successor(&terminator), unmatched.target());

    let (operations, terminator) = block(&elaborated, unmatched.target());

    assert!(operations.is_empty());
    assert_eq!(block(&elaborated, successor(&terminator)), (Vec::new(), RETURN));
}

#[test]
fn an_owner_that_ends_by_its_variants_keeps_its_flags_until_every_variant_was_tested() {
    let mut body = Body::new();
    let parameter = body.storage(MirStorageKind::Parameter(0));
    let owner = body.storage(MirStorageKind::Local);

    let payload = [1, 2].map(|raw| {
        let variant = UnionVariantSymbolId::from_symbol_id(SymbolId::new(raw));
        let field = UnionPayloadFieldSymbolId::from_symbol_id(SymbolId::new(raw + 2));

        (
            variant,
            owner.project(MirProjectionKind::ActiveUnionPayloadField { variant, field }, body.ty),
        )
    });

    let [entry, exit] = [body.block(), body.block()];

    body.store(entry, &owner, MirOperand::Copy(parameter));
    body.end(entry, goto(exit));

    let candidate = body.candidate(exit, MirCleanupPhase::LifecycleResolution, &owner);

    body.end(exit, RETURN);

    let ends = payload.iter().enumerate().map(|(flag, (variant, member))| {
        MirValueEnd::new(
            owner.clone(),
            None,
            MirEndAction::Matched(MirMatchedEnds::new(
                MirPatternPredicate::ActiveUnionVariant(*variant),
                [MirValueEnd::new(
                    member.clone(),
                    Some(flag),
                    MirEndAction::Cleanup,
                )],
            )),
        )
    });

    let flags = payload.iter().map(|(_, member)| {
        MirDropFlag::new(
            owner.storage(),
            [MirDropFlagStep::Part(
                member.projections()[0].kind().clone(),
            )],
        )
    });

    let plan = MirCleanupPlan::new([MirExitCleanup::new([candidate], ends)], flags);

    let (_, elaborated, _) = elaborate(body, entry, &plan);

    // Follow the path on which no variant matches. Only the block after the last test clears the flags.
    let mut current = exit;
    let mut tests = 0;

    loop {
        let (operations, terminator) = block(&elaborated, current);

        current = match terminator {
            MirTerminatorKind::PatternBranch { unmatched, .. } => {
                tests += 1;

                unmatched.target()
            }
            MirTerminatorKind::Goto(edge) => edge.target(),
            terminator => {
                assert_eq!(terminator, RETURN);
                assert_eq!((tests, operations.len()), (2, 2), "the exit clears both flags at its end");

                break;
            }
        };

        assert!(operations.is_empty(), "a variant's test leaves the flags of the other variants");
    }
}

#[test]
fn a_run_of_blocks_becomes_one_block_and_keeps_the_order_in_which_it_reads_storage() {
    let mut body = Body::new();

    let owner = body.storage(MirStorageKind::Temporary);
    let entry = body.block();
    let middle = body.block();
    let last = body.block();

    let value = body
        .builder
        .push_block_parameter(middle, body.source.clone(), body.ty)
        .expect("parameter fits");

    let returned = body
        .builder
        .push_block_parameter(last, body.source.clone(), body.ty)
        .expect("parameter fits");

    let first = MirOperand::Constant { value: test_constant_value(), ty: body.ty };

    body.store(entry, &owner, first.clone());

    body.end(entry, MirTerminatorKind::Goto(MirEdge::new(middle, [first.clone()])));

    body.store(middle, &owner, MirOperand::Value(value));

    body.end(
        middle,
        MirTerminatorKind::Goto(MirEdge::new(last, [MirOperand::Move(owner.clone())])),
    );

    body.end(
        last,
        MirTerminatorKind::Return {
            value: Some(MirOperand::Value(returned)),
            report: None,
        },
    );

    let joined = merge_blocks(body.builder.finish(entry)).expect("joined body fits");
    let stores = joined.operations().len();

    assert_eq!(joined.blocks().len(), 1);
    assert_eq!(stores, 2);

    assert!(joined.operations().iter().all(|operation| matches!(
        operation.kind(),
        MirOperationKind::Store { value, .. } if *value == first
    )));

    assert_eq!(
        joined.blocks()[0].terminator().kind(),
        &MirTerminatorKind::Return { value: Some(MirOperand::Move(owner)), report: None }
    );
}

#[test]
fn a_value_read_from_storage_is_not_carried_past_a_write_to_it() {
    let mut body = Body::new();

    let owner = body.storage(MirStorageKind::Temporary);
    let entry = body.block();
    let last = body.block();

    let read = body
        .builder
        .push_block_parameter(last, body.source.clone(), body.ty)
        .expect("parameter fits");

    let constant = MirOperand::Constant { value: test_constant_value(), ty: body.ty };

    body.store(entry, &owner, constant.clone());

    body.end(
        entry,
        MirTerminatorKind::Goto(MirEdge::new(last, [MirOperand::Copy(owner.clone())])),
    );

    body.store(last, &owner, constant);

    body.end(
        last,
        MirTerminatorKind::Return { value: Some(MirOperand::Value(read)), report: None },
    );

    let joined = merge_blocks(body.builder.finish(entry)).expect("unchanged body fits");

    assert_eq!(joined.blocks().len(), 2);
}
