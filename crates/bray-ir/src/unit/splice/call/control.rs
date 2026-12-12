use super::super::mapping::LocalIds;
use super::values::InlineValues;
use bray_symbols::TypeId;

use crate::unit::local_id_remap::{MirLocalIdMapping, remap_operation, remap_report_edge, remap_terminator};
use crate::{
    MirBlockId, MirCallReportEdge, MirCapacityError, MirEdge, MirImmediateValue, MirOperand, MirOperationId,
    MirOperationKind, MirPlace, MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder, MirValueId,
};

/// The edges of the call site that an inlined body takes instead of returning normally.
#[derive(Clone, Copy)]
pub(super) struct InlineExits<'unit> {
    /// The caller's value for the result of the call, and its type.
    pub(super) result: Option<(MirValueId, TypeId)>,
    /// The edge of a normal return that leaves a report.
    pub(super) reported: Option<&'unit MirCallReportEdge>,
    /// The edges of a panic and a cancellation.
    pub(super) failure: Option<(&'unit MirCallReportEdge, &'unit MirCallReportEdge)>,
}

pub(super) fn copy_inline_body(
    callee: &MirUnit,
    ids: &mut LocalIds<'_>,
    builder: &mut MirUnitBuilder,
    join: MirBlockId,
    exits: InlineExits<'_>,
    caller_ids: &mut LocalIds<'_>,
    values: &InlineValues,
) -> Result<(), MirCapacityError> {
    for (old, block) in callee.blocks_with_ids() {
        ids.parameters = values.parameters[&old].clone();

        let retained = &values.retained[&old];

        values.map_caller(caller_ids, retained.iter().copied());

        let destination = ids.block(old);

        for id in block.operations() {
            copy_operation(callee, *id, destination, ids, builder)?;
        }

        let mut kind = block.terminator().kind().clone();

        remap_terminator(&mut kind, ids);

        if !matches!(
            kind,
            MirTerminatorKind::Return { .. }
                | MirTerminatorKind::PropagatePanic { .. }
                | MirTerminatorKind::PropagateCancellation { .. }
        ) {
            kind.try_for_each_edge_mut::<()>(|edge| {
                *edge = MirEdge::new(
                    edge.target(),
                    edge.arguments()
                        .iter()
                        .cloned()
                        .chain(
                            values
                                .parameter_order
                                .iter()
                                .map(|parameter| MirOperand::Value(ids.parameters[parameter])),
                        )
                        .chain(retained.iter().copied().map(MirOperand::Value)),
                );

                Ok(())
            })
            .expect("edge arguments can be extended");
        }

        let kind = inline_outcome(
            builder,
            destination,
            block.terminator().source(),
            kind,
            (join, retained),
            exits,
            caller_ids,
        )?;

        builder.set_terminator(destination, block.terminator().source().clone(), kind);
    }

    Ok(())
}

pub(super) fn copy_operation(
    unit: &MirUnit,
    id: MirOperationId,
    destination: MirBlockId,
    ids: &LocalIds<'_>,
    builder: &mut MirUnitBuilder,
) -> Result<(), MirCapacityError> {
    let operation = unit.operation(id).expect("operation exists");
    let mut kind = operation.kind().clone();

    remap_operation(&mut kind, ids);

    let ty = operation
        .result()
        .map(|value| ids.ty(unit.value(value).expect("operation result").ty()));

    let actual = builder.push_operation(destination, operation.source().clone(), kind, ty)?;

    assert_eq!(actual.result(), operation.result().map(|value| ids.value(value)));

    Ok(())
}

pub(super) fn store(
    builder: &mut MirUnitBuilder,
    block: MirBlockId,
    source: &crate::MirSourceAnchor,
    destination: MirPlace,
    value: MirOperand,
) -> Result<(), MirCapacityError> {
    builder.push_operation(
        block,
        source.clone(),
        MirOperationKind::Store { kind: MirStoreKind::Initialize, destination, value },
        None,
    )?;

    Ok(())
}

fn inline_outcome(
    builder: &mut MirUnitBuilder,
    block: MirBlockId,
    source: &crate::MirSourceAnchor,
    kind: MirTerminatorKind,
    normal: (MirBlockId, &[MirValueId]),
    exits: InlineExits<'_>,
    ids: &LocalIds<'_>,
) -> Result<MirTerminatorKind, MirCapacityError> {
    // A body without a result returns no operand, where the call still has a value of the unit type.
    let returned = |value: Option<MirOperand>| {
        value.or_else(|| {
            exits
                .result
                .map(|(_, ty)| MirOperand::Immediate { value: MirImmediateValue::Unit, ty })
        })
    };

    let (report, edge, value) = match kind {
        MirTerminatorKind::Return { value, report: None } => {
            return Ok(MirTerminatorKind::Goto(MirEdge::new(
                normal.0,
                returned(value)
                    .into_iter()
                    .chain(normal.1.iter().copied().map(MirOperand::Value)),
            )));
        }
        MirTerminatorKind::Return { value, report: Some(report) } => {
            (report, exits.reported.expect("checked report exit"), returned(value))
        }
        MirTerminatorKind::PropagatePanic { report, .. } => {
            (report, exits.failure.expect("checked panic exit").0, None)
        }
        MirTerminatorKind::PropagateCancellation { report, .. } => {
            (report, exits.failure.expect("checked cancellation exit").1, None)
        }
        kind => return Ok(kind),
    };

    // The edge belongs to the caller, so its copy here names this block's copies of the caller's values.
    let mut edge = edge.clone();

    remap_report_edge(&mut edge, ids);
    store(builder, block, source, edge.report().clone(), report)?;

    // The call's result has no value of its own on an exit that skips the join.
    let returned = exits
        .result
        .map(|(result, _)| ids.value(result))
        .zip(value)
        .into_iter()
        .collect();

    let arguments = edge.edge().arguments().iter().cloned().map(|mut argument| {
        argument.substitute_values(&returned);

        argument
    });

    Ok(MirTerminatorKind::Goto(MirEdge::new(edge.target(), arguments)))
}
