use bray_ir::{
    MirBlockKind, MirCleanupPhase, MirCleanupState, MirEdge, MirOperand, MirOperationKind, MirPlace, MirPlaceEffect,
    MirSourceAnchor, MirStorageKind, MirTerminatorKind, MirUnitBuilder, MirUnitKind,
};
use bray_symbols::{
    BorrowKind, CallableDefinitionId, ConstantValueData, ConstantValueKind, SemanticValueStore, TypeData, TypeId,
};

use super::CleanupOutcome;

/// Returns a synchronous body's builder with one cleanup outcome. Every type the test needs is the empty tuple.
fn fixture() -> (MirUnitBuilder, MirSourceAnchor, CleanupOutcome, TypeId) {
    let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");
    let ty = values.intern_type(TypeData::tuple([])).expect("fixture type must be interned");

    // The three cleanup states only need distinct constants.
    let states = [
        ConstantValueKind::Boolean(false),
        ConstantValueKind::Boolean(true),
        ConstantValueKind::Unit,
    ]
    .map(|kind| {
        values
            .intern_constant_value(ConstantValueData::new(ty, kind))
            .expect("fixture constant must be interned")
    });

    let bound = bray_testing::test_bound_unit(61);
    let source = MirSourceAnchor::from(bound.key().source());

    let mut builder = MirUnitBuilder::for_bound(
        bray_mir_construction::MirConstructionCapability::obtain(),
        bound.identity(),
        MirUnitKind::Synchronous,
        bray_testing::test_mir_target(),
    );

    let runtime_abi = builder.target().runtime_abi();

    let outcome = CleanupOutcome::allocate(
        &mut builder,
        &source,
        ty,
        ty,
        ty,
        runtime_abi,
        (ty, states),
        MirStorageKind::Temporary,
    )
    .expect("fixture outcome fits");

    (builder, source, outcome, ty)
}

#[test]
fn a_child_panic_beneath_a_cancellation_is_reported_at_once() {
    let (mut builder, source, outcome, ty) = fixture();

    let block = builder.push_block(source.clone(), MirBlockKind::Ordinary).expect("block fits");
    let done = builder.push_block(source.clone(), MirBlockKind::Ordinary).expect("block fits");

    let child = builder
        .push_storage(source.clone(), MirStorageKind::Temporary, ty)
        .expect("storage fits");

    outcome
        .retain_child_panic(
            &mut builder,
            block,
            &source,
            MirEdge::new(done, []),
            MirOperand::Move(MirPlace::new(child, [], ty)),
        )
        .expect("retention fits");

    let terminators = builder.terminated_blocks().collect::<std::collections::BTreeMap<_, _>>();

    let MirTerminatorKind::Switch { cases, .. } = terminators[&block].kind() else {
        panic!("the retention dispatches on the collected state");
    };

    let cancelled = outcome.state_value(MirCleanupState::Cancelled);

    let [case] = &cases[..] else {
        panic!("only a cancellation reports the panic at once: {cases:?}");
    };

    assert_eq!(case.value(), cancelled);

    let reported = case.edge().target();

    assert!(matches!(
        builder.last_operation(reported).map(bray_ir::MirOperation::kind),
        Some(MirOperationKind::ReportPanic { .. })
    ));

    assert!(matches!(terminators[&reported].kind(), MirTerminatorKind::Goto(edge) if edge.target() == done));

    assert!(
        terminators.values().all(|terminator| !matches!(
            terminator.kind(),
            MirTerminatorKind::Switch { cases, .. } if cases.iter().any(|case| case.value() == cancelled && case.edge().target() != reported)
        )),
        "a cancellation keeps its outcome only through the report"
    );
}

#[test]
fn a_reported_error_is_borrowed_then_ends_as_on_a_failing_exit() {
    let (mut builder, source, outcome, ty) = fixture();

    let entry = builder.push_block(source.clone(), MirBlockKind::Ordinary).expect("block fits");

    let error = builder
        .push_storage(source.clone(), MirStorageKind::Temporary, ty)
        .expect("storage fits");

    let end = outcome
        .report_incident(
            &mut builder,
            entry,
            &source,
            MirOperand::Move(MirPlace::new(error, [], ty)),
            CallableDefinitionId::try_new(
                bray_symbols::FinalizerSymbolId::from_symbol_id(bray_symbols::SymbolId::new(1)).into(),
            )
            .expect("a finalizer is a callable declaration"),
        )
        .expect("report fits");

    builder.set_terminator(end, source, MirTerminatorKind::Unreachable);

    let unit = builder.finish(entry);

    let operations = |block| {
        unit.block(block)
            .expect("the report's blocks belong to the body")
            .operations()
            .iter()
            .map(|id| unit.operation(*id).expect("a block lists operations of its body").kind())
            .collect::<Vec<_>>()
    };

    let [MirOperationKind::Store { destination, .. }, report] = operations(entry)[..] else {
        panic!("the error is stored and reported where it arrives: {:?}", operations(entry));
    };

    let MirOperationKind::Async(bray_ir::MirAsyncOperation::ReportCleanupIncident { incident, .. }) = report else {
        panic!("the stored error is reported: {report:?}");
    };

    assert_eq!(incident, destination);

    let mut effects = Vec::new();

    report.for_each_place_effect(|storage, _, effect| effects.push((storage, effect)));

    assert_eq!(effects, [(destination.storage(), MirPlaceEffect::Borrow(BorrowKind::Shared))]);

    // After the report, the body ends the error as on a failing exit: it cancels the error's tasks, then runs its
    // finalizer and destructor.
    let MirTerminatorKind::BeginCleanup(broadcast) = unit.block(entry).expect("entry exists").terminator().kind()
    else {
        panic!("the end of the reported error starts with its task cancellation");
    };

    assert!(matches!(
        operations(broadcast.edge().target())[..],
        [MirOperationKind::Cleanup { phase: MirCleanupPhase::TaskCancellation, place, .. }] if place == destination
    ));

    let mut block = broadcast.edge().target();

    let resolution = loop {
        match unit
            .block(block)
            .expect("the end's blocks belong to the body")
            .terminator()
            .kind()
        {
            MirTerminatorKind::Goto(next) => block = next.target(),
            MirTerminatorKind::ContinueCleanup(resolution) => break resolution.edge().target(),
            other => panic!("task cancellation continues to lifecycle resolution: {other:?}"),
        }
    };

    assert!(matches!(
        operations(resolution)[..],
        [MirOperationKind::Cleanup { phase: MirCleanupPhase::LifecycleResolution, place, .. }] if place == destination
    ));
}
