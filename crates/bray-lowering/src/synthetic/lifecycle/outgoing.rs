use bray_ir::{MirCapacityError, MirOperationKind, MirRuntimeReference, MirTerminatorKind, MirUnitBuilder};
use bray_runtime_interface::{RuntimeAbiRole, RuntimeAbiVersion};
use bray_symbols::TypeId;

pub(super) fn discharge_owner(builder: &mut MirUnitBuilder, ty: TypeId) -> Result<(), MirCapacityError> {
    let abi = builder.target().runtime_abi();

    let exits = builder
        .terminated_blocks()
        .filter(|&(_id, terminal)| {
            matches!(
                terminal.kind(),
                MirTerminatorKind::Return { .. }
                    | MirTerminatorKind::PropagatePanic { .. }
                    | MirTerminatorKind::PropagateCancellation { .. }
            )
        })
        .map(|(id, terminal)| (id, terminal.source().clone()))
        .collect::<Vec<_>>();

    for (block, source) in exits {
        builder.push_operation(block, source, discharge(abi, ty), None)?;
    }

    Ok(())
}

/// Returns the operation that gives back the capacity that a value of `ty` got when it was made.
pub(super) fn discharge(abi: RuntimeAbiVersion, ty: TypeId) -> MirOperationKind {
    MirOperationKind::DischargeOutgoing {
        owner: bray_ir::MirOutgoingOwner::Value(ty),
        runtime: MirRuntimeReference::new(RuntimeAbiRole::OutgoingDischarge, abi),
    }
}
