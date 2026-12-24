use std::collections::BTreeMap;

use bray_bound_tree::{BoundNodeOrigin, BoundUnitKey, StoragePlan};
use bray_ir::{
    MirBlockId, MirBlockKind, MirCapacityError, MirCleanupPlan, MirCleanupReport, MirCleanupScalars, MirOperationId,
    MirPlace, MirSourceAnchor, MirTargetContract, MirTerminatorKind, MirUnit, MirUnitBuilder,
};
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData, TypeId};

use super::LoweringError;
use super::end_calls::{EndCallWriter, EndCalls, owned_target};
use super::owned::reach_owned_target;

/// Creates a body that does nothing, for a check of what holds for the inputs of a declaration without a body.
///
/// # Errors
///
/// Returns an error when the body does not fit its identity spaces.
pub fn lower_empty_body(key: &BoundUnitKey, target: MirTargetContract) -> Result<MirUnit, MirCapacityError> {
    let source = MirSourceAnchor::source(BoundNodeOrigin::source(key.source()));
    let mut builder = MirUnitBuilder::for_declaration(MirConstructionCapability::obtain(), key.clone(), target);
    let entry = builder.push_block(source.clone(), MirBlockKind::Ordinary)?;

    builder.set_terminator(entry, source, MirTerminatorKind::Return { value: None });

    Ok(builder.finish(entry))
}

/// Replaces what calls of a lowered body promise, for a check of the body that relies on stronger contracts.
pub fn record_call_behaviors(
    unit: MirUnit,
    behaviors: impl IntoIterator<Item = (MirOperationId, std::sync::Arc<bray_symbols::CallablePhaseBehaviors>)>,
) -> MirUnit {
    unit.with_call_behaviors(MirConstructionCapability::obtain(), behaviors)
}

/// Records the places of a lowered body that its raw reads and writes reach, as the flow checker found them.
pub fn record_raw_accesses(unit: MirUnit, accesses: impl IntoIterator<Item = (MirOperationId, MirPlace)>) -> MirUnit {
    unit.with_accessed_places(MirConstructionCapability::obtain(), accesses)
}

/// Adds storage that a body reaches without naming it, and returns its identity. Only the flow checker uses such a
/// body.
pub fn add_reached_storage(
    unit: MirUnit,
    source: MirSourceAnchor,
    kind: bray_ir::MirStorageKind,
    ty: bray_symbols::TypeId,
) -> (MirUnit, bray_ir::MirStorageId) {
    unit.with_reached_storage(MirConstructionCapability::obtain(), source, kind, ty)
}

/// Records the properties of the target that the flow checker relied on when it decided about a lowered body.
pub fn record_assumed_targets(unit: MirUnit, targets: bray_symbols::TargetInputs) -> MirUnit {
    unit.with_assumed_targets(MirConstructionCapability::obtain(), targets)
}

/// Leaves in a lowered body only the asserted checks whose result the flow checker did not prove.
pub fn record_decided_checks(unit: MirUnit, results: &BTreeMap<MirBlockId, bool>) -> MirUnit {
    unit.with_decided_checks(MirConstructionCapability::obtain(), results)
}

/// Replaces the cleanup candidates of a lowered body with the value ends of a cleanup plan. `storage` is the storage plan
/// the body was lowered with.
///
/// # Errors
///
/// Returns an error when the elaborated body does not fit its identity spaces.
pub fn elaborate_cleanup(
    unit: &MirUnit,
    plan: &MirCleanupPlan,
    scalars: &MirCleanupScalars,
    values: &SemanticValueStore,
    storage: &StoragePlan,
) -> Result<MirUnit, MirCapacityError> {
    let reach_target = |builder: &mut MirUnitBuilder, block: MirBlockId, source: &MirSourceAnchor, owner: &MirPlace| {
        let call = storage
            .owned_borrow(owner.ty(), BorrowKind::Mutable)
            .unwrap_or_else(|| panic!("the body reached the target of {owner:?} to move a part out of it"));

        reach_owned_target(builder, values, block, source, owner, call, None)
    };

    bray_ir::elaborate_cleanup(MirConstructionCapability::obtain(), unit, plan, scalars, &reach_target, None)
}

/// Returns a lowered body for proofs about what the ends of its values run. It makes each finalizer and destructor in
/// `calls` that a value end of the cleanup plan runs as a call of its own. Nothing runs this body. `storage` is the
/// storage plan the body was lowered with.
///
/// # Errors
///
/// Returns an error when the body does not fit its identity spaces.
pub fn expose_end_calls(
    unit: &MirUnit,
    plan: &MirCleanupPlan,
    scalars: &MirCleanupScalars,
    values: &SemanticValueStore,
    storage: &StoragePlan,
    calls: &EndCalls,
) -> Result<MirUnit, MirCapacityError> {
    let reach_target = |builder: &mut MirUnitBuilder, _: MirBlockId, source: &MirSourceAnchor, owner: &MirPlace| {
        let call = storage
            .owned_borrow(owner.ty(), BorrowKind::Mutable)
            .unwrap_or_else(|| panic!("the body reached the target of {owner:?} to move a part out of it"));

        let TypeData::OwnedIndirection { target, .. } = values.type_data(owner.ty()) else {
            panic!("only an owned indirection has an owned target: {owner:?}");
        };

        owned_target(builder, source, owner, *target, call.result())
    };

    let end_calls = |builder: &mut MirUnitBuilder,
                     block: MirBlockId,
                     source: &MirSourceAnchor,
                     place: &MirPlace,
                     finalizes: bool| {
        EndCallWriter { types: calls, source }.end(builder, block, place, finalizes, &mut Vec::new())
    };

    let capability = MirConstructionCapability::obtain();

    bray_ir::elaborate_cleanup(capability, unit, plan, scalars, &reach_target, Some(&end_calls))
}

/// Returns the body that calls enter which don't go through a trait, without its entry checks.
///
/// # Errors
///
/// Returns an error when the reduced body does not fit its identity spaces.
pub fn enter_directly(unit: MirUnit) -> Result<MirUnit, MirCapacityError> {
    bray_ir::enter_directly(MirConstructionCapability::obtain(), unit)
}

/// Removes the cleanup control flow of an elaborated body that cannot run or has no effect.
///
/// `reports` returns what ending a value of a type may report.
///
/// # Errors
///
/// Returns an error when the reduced body does not fit its identity spaces.
pub fn prune_cleanup(unit: MirUnit, reports: &dyn Fn(TypeId) -> MirCleanupReport) -> Result<MirUnit, LoweringError> {
    Ok(bray_ir::prune_cleanup(
        MirConstructionCapability::obtain(),
        unit,
        Some(reports),
    )?)
}
