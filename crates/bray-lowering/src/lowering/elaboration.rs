use bray_ir::{MirCapacityError, MirCleanupPlan, MirCleanupReport, MirCleanupReports, MirCleanupScalars, MirUnit};
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{SemanticValueStore, TypeId};

use super::LoweringError;
use crate::cleanup_outcome::CleanupOutcome;

/// Replaces the cleanup candidates of a lowered body with the value ends of a cleanup plan.
///
/// # Errors
///
/// Returns an error when the elaborated body does not fit its identity spaces.
pub fn elaborate_cleanup(
    unit: &MirUnit,
    plan: &MirCleanupPlan,
    scalars: &MirCleanupScalars,
) -> Result<MirUnit, MirCapacityError> {
    bray_ir::elaborate_cleanup(MirConstructionCapability::obtain(), unit, plan, scalars)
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

    Ok(bray_ir::prune_cleanup(MirConstructionCapability::obtain(), unit, &reports)?)
}
