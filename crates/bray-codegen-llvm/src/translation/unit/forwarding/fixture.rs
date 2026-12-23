use bray_ir::{
    MirBlockId, MirBlockKind, MirCallReportEdge, MirEdge, MirOperand, MirOperationKind, MirPlace, MirRuntimeReference,
    MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind,
};
use bray_runtime_interface::RuntimeAbiRole;

pub(in crate::translation::unit) struct Fixture {
    pub(in crate::translation::unit) builder: MirUnitBuilder,
    pub(in crate::translation::unit) source: MirSourceAnchor,
    pub(in crate::translation::unit) entry: MirBlockId,
    pub(in crate::translation::unit) completed: MirBlockId,
    pub(in crate::translation::unit) panicked: MirBlockId,
    pub(in crate::translation::unit) cancelled: MirBlockId,
    pub(in crate::translation::unit) report: MirPlace,
    pub(in crate::translation::unit) primary: MirPlace,
}

/// A checked call whose panic route moves its report into a primary slot and propagates it.
pub(in crate::translation::unit) fn fixture() -> Fixture {
    let bound = bray_testing::test_bound_unit(612);
    let source = MirSourceAnchor::from(bound.key().source());
    let target = bray_testing::test_mir_target();
    let runtime = target.runtime_abi();

    let mut builder = MirUnitBuilder::for_bound(
        bray_mir_construction::MirConstructionCapability::obtain(),
        bound.identity(),
        MirUnitKind::Synchronous,
        target,
    );

    let [entry, completed, panicked, cancelled] = std::array::from_fn(|_| {
        builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space")
    });

    let ty = bray_testing::test_mir_type();

    let [report, primary] = std::array::from_fn(|_| {
        let storage = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, ty)
            .expect("fixture storage must fit its identity space");

        MirPlace::new(storage, [], ty)
    });

    builder
        .push_operation(
            entry,
            source.clone(),
            MirOperationKind::AdmitOutgoing {
                owner: bray_ir::MirOutgoingOwner::Value(ty),
                runtime: MirRuntimeReference::new(RuntimeAbiRole::OutgoingAdmission, runtime),
            },
            None,
        )
        .expect("fixture operation must fit its identity space");

    builder
        .push_operation(
            panicked,
            source.clone(),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: primary.clone(),
                value: MirOperand::Move(report.clone()),
            },
            None,
        )
        .expect("fixture operation must fit its identity space");

    let propagation = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, runtime);

    let terminators = [
        (
            entry,
            MirTerminatorKind::CheckCallOutcome {
                completed: MirEdge::new(completed, []),
                panicked: MirCallReportEdge::new(MirEdge::new(panicked, []), report.clone()),
                cancelled: MirCallReportEdge::new(MirEdge::new(cancelled, []), report.clone()),
                returned_input: None,
            },
        ),
        (completed, MirTerminatorKind::Return { value: None }),
        (
            panicked,
            MirTerminatorKind::PropagatePanic {
                report: MirOperand::Move(primary.clone()),
                runtime: propagation,
            },
        ),
        (cancelled, MirTerminatorKind::Unreachable),
    ];

    for (block, terminator) in terminators {
        builder.set_terminator(block, source.clone(), terminator);
    }

    Fixture {
        builder,
        source,
        entry,
        completed,
        panicked,
        cancelled,
        report,
        primary,
    }
}

/// Adds a block that constructs a report and hands it to `finish`.
pub(in crate::translation::unit) fn constructed(
    finish: impl FnOnce(&mut MirUnitBuilder, MirBlockId, MirOperand, &MirPlace),
) -> (MirUnit, bray_ir::MirOperationId, MirBlockId, MirPlace) {
    let Fixture { mut builder, source, entry, primary, .. } = fixture();

    let block = builder
        .push_block(source.clone(), MirBlockKind::Ordinary)
        .expect("fixture block must fit its identity space");

    let construction = builder
        .push_operation(
            block,
            source,
            MirOperationKind::PanicReport(bray_ir::MirPanicCause::Assertion(None)),
            Some(primary.ty()),
        )
        .expect("fixture operation must fit its identity space");

    let report = MirOperand::Value(construction.result().expect("report construction publishes its report"));

    finish(&mut builder, block, report, &primary);

    (builder.finish(entry), construction.operation(), block, primary)
}
