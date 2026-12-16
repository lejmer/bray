use bray_ir::{
    MirBlockKind, MirCleanupState, MirEdge, MirOperand, MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind,
    MirTerminatorKind, MirUnitBuilder, MirUnitKind,
};
use bray_symbols::{ConstantValueData, ConstantValueKind, SemanticValueStore, TypeData};

use super::CleanupOutcome;

#[test]
fn a_child_panic_beneath_a_cancellation_is_reported_at_once() {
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
