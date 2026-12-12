use std::collections::BTreeMap;

use bray_bound_tree::StoragePlan;
use bray_ir::{
    MirBlockId, MirCapacityError, MirCleanupPlan, MirCleanupReport, MirCleanupReports, MirCleanupScalars,
    MirOperationId, MirPlace, MirSourceAnchor, MirUnit, MirUnitBuilder,
};
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{BorrowKind, SemanticValueStore, TypeId};

use super::LoweringError;
use super::owned::reach_owned_target;
use crate::cleanup_outcome::CleanupOutcome;

/// Records the places of a lowered body that its raw reads and writes reach, as the body check found them.
pub fn record_raw_accesses(unit: MirUnit, accesses: impl IntoIterator<Item = (MirOperationId, MirPlace)>) -> MirUnit {
    unit.with_accessed_places(MirConstructionCapability::obtain(), accesses)
}

/// Leaves in a lowered body only the asserted checks whose result the body check did not prove.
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

    bray_ir::elaborate_cleanup(MirConstructionCapability::obtain(), unit, plan, scalars, &reach_target)
}

/// Removes the cleanup control flow of an elaborated body that cannot run or has no effect.
///
/// `state` is the type of a collection's state, and `reports` returns what ending a value of a type may report.
///
/// # Errors
///
/// Returns an error when the reduced body does not fit its identity spaces.
pub fn prune_cleanup(
    unit: MirUnit,
    values: &SemanticValueStore,
    state: TypeId,
    reports: &dyn Fn(TypeId) -> MirCleanupReport,
) -> Result<MirUnit, LoweringError> {
    let (_, [_, incidents, ..]) = CleanupOutcome::state_constants(values, state)?;

    let reports = MirCleanupReports { of: reports, incidents };

    Ok(bray_ir::prune_cleanup(
        MirConstructionCapability::obtain(),
        unit,
        Some(&reports),
    )?)
}
