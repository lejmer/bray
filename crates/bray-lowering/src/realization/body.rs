use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirCapacityError, MirImmediateValue, MirOperand, MirOperationId, MirOperationKind, MirPlace,
    MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder, reconstruct_with_edits,
};
use bray_mir_construction::MirConstructionCapability;
use bray_runtime_interface::ExecutionLaneRequirement;

/// Removes outgoing admissions and discharges whose owners need no cleanup capacity.
///
/// `empty` names the admission and discharge operations whose concrete cleanup requirements are
/// empty. A removed admission continues on its completed edge and initializes its report storage
/// with an empty report. Returns `None` when `empty` names no operation.
pub fn resolve_empty_admissions(
    unit: &MirUnit,
    empty: &BTreeSet<MirOperationId>,
) -> Result<Option<MirUnit>, MirCapacityError> {
    if empty.is_empty() {
        return Ok(None);
    }

    let mut terminators = BTreeMap::new();
    let mut reports = Vec::new();

    for (id, block) in unit.blocks_with_ids() {
        for operation_id in block.operations() {
            if !empty.contains(operation_id) {
                continue;
            }

            let operation = unit
                .operation(*operation_id)
                .expect("checked operation exists");

            if !matches!(operation.kind(), MirOperationKind::AdmitOutgoing { .. }) {
                continue;
            }

            assert_eq!(
                block.operations().last(),
                Some(operation_id),
                "admission ends at its checked completion boundary"
            );

            let MirTerminatorKind::CheckCallOutcome {
                completed,
                completed_report,
                ..
            } = block.terminator().kind()
            else {
                panic!("admission retains its checked completion boundary");
            };

            terminators.insert(id, MirTerminatorKind::Goto(completed.clone()));

            if let Some(report) = completed_report {
                assert!(
                    report.projections().is_empty(),
                    "invocation reports use private storage"
                );

                reports.push((id, report.clone(), operation.source().clone()));
            }
        }
    }

    // Apply the proven transitions atomically: dead ownership ends must disappear
    // before demanding helpers, even in synchronous generic constructors.
    let (unit, mappings) = reconstruct_with_edits(
        MirConstructionCapability::obtain(),
        unit,
        &terminators,
        empty,
        &BTreeMap::new(),
    )?;

    let mut builder = None;

    for (block, report, source) in reports {
        let (Some(block), Some(storage)) =
            (mappings.block(block), mappings.storage(report.storage()))
        else {
            continue;
        };

        let builder = builder.get_or_insert_with(|| {
            MirUnitBuilder::for_expansion(MirConstructionCapability::obtain(), &unit)
        });

        let destination = MirPlace::new(storage, [], report.ty());

        builder.push_operation(
            block,
            source,
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination,
                value: MirOperand::Immediate {
                    ty: report.ty(),
                    value: MirImmediateValue::EmptyPanicReport,
                },
            },
            None,
        )?;
    }

    let Some(mut builder) = builder else {
        return Ok(Some(unit));
    };

    if let Some(descriptor) = unit.frame_descriptor() {
        builder.set_frame_descriptor(descriptor.clone());
    }

    Ok(Some(builder.finish(unit.entry())))
}

/// Retains only the synchronous body after its cleanup entries have been handed to callers.
pub fn synchronous_body(unit: &MirUnit) -> Result<MirUnit, MirCapacityError> {
    unit.synchronous_body(MirConstructionCapability::obtain())
}

/// Realizes callback execution requirements without changing control flow or identity.
pub fn with_frame_execution_requirements(
    unit: MirUnit,
    requirements: &[[&'static [ExecutionLaneRequirement]; 3]],
) -> MirUnit {
    unit.with_frame_execution_requirements(MirConstructionCapability::obtain(), requirements)
}
