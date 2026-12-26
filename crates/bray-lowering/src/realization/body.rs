use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirCapacityError, MirOperationId, MirOperationKind, MirRuntimeReference, MirTerminatorKind, MirUnit,
    reconstruct_with_edits,
};
use bray_mir_construction::MirConstructionCapability;
use bray_runtime_interface::{ExecutionLaneRequirement, RuntimeAbiRole};

/// Removes outgoing admissions and discharges whose owners need no cleanup capacity.
///
/// `empty` names the admission and discharge operations whose concrete cleanup requirements are
/// empty. A removed admission continues on its completed edge. Returns `None` when `empty` names no operation.
pub fn resolve_empty_admissions(
    unit: &MirUnit,
    empty: &BTreeSet<MirOperationId>,
) -> Result<Option<MirUnit>, MirCapacityError> {
    if empty.is_empty() {
        return Ok(None);
    }

    let mut terminators = BTreeMap::new();

    for (id, block) in unit.blocks_with_ids() {
        for operation_id in block.operations() {
            if !empty.contains(operation_id) {
                continue;
            }

            let operation = unit.operation(*operation_id).expect("checked operation exists");

            if !matches!(operation.kind(), MirOperationKind::AdmitOutgoing { .. }) {
                continue;
            }

            assert_eq!(
                block.operations().last(),
                Some(operation_id),
                "admission ends at its checked completion boundary"
            );

            let MirTerminatorKind::CheckCallOutcome { completed, .. } = block.terminator().kind() else {
                panic!("admission retains its checked completion boundary");
            };

            terminators.insert(id, MirTerminatorKind::Goto(completed.clone()));
        }
    }

    // Apply the proven transitions atomically: dead ownership ends must disappear
    // before demanding helpers, even in synchronous generic constructors.
    let (unit, _) =
        reconstruct_with_edits(MirConstructionCapability::obtain(), unit, &terminators, empty, &BTreeMap::new())?;

    Ok(Some(unit))
}

/// Lets the admissions and discharges in `waiting` secure the wait for the async finalizer of their owner.
pub fn with_waiting_owners(unit: MirUnit, waiting: &BTreeSet<MirOperationId>) -> MirUnit {
    unit.with_waiting_owners(MirConstructionCapability::obtain(), waiting)
}

/// Retains only the synchronous body after its cleanup entries have been handed to callers.
pub fn synchronous_body(unit: &MirUnit) -> Result<MirUnit, MirCapacityError> {
    unit.synchronous_body(MirConstructionCapability::obtain())
}

/// Replaces the awaits of the futures that `creations` create with ordinary calls. The functions must never suspend.
pub fn complete_awaited_calls(
    unit: &MirUnit,
    creations: &BTreeSet<MirOperationId>,
) -> Result<MirUnit, MirCapacityError> {
    bray_ir::complete_awaited_calls(MirConstructionCapability::obtain(), unit, creations)
}

/// Returns the body of an async function that never suspends as the body of an ordinary function.
pub fn directly_completing_body(unit: &MirUnit) -> Result<MirUnit, MirCapacityError> {
    let propagation = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, unit.target().runtime_abi());

    bray_ir::directly_completing_body(MirConstructionCapability::obtain(), unit, propagation)
}

/// Lets temporaries that only pass one value along share one storage.
pub fn join_moved_slots(unit: MirUnit) -> Result<MirUnit, MirCapacityError> {
    bray_ir::join_moved_slots(MirConstructionCapability::obtain(), unit)
}

/// Realizes callback execution requirements without changing control flow or identity.
pub fn with_frame_execution_requirements(
    unit: MirUnit,
    requirements: &[[&'static [ExecutionLaneRequirement]; 3]],
) -> MirUnit {
    unit.with_frame_execution_requirements(MirConstructionCapability::obtain(), requirements)
}
