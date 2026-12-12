use bray_ir::{MirCapacityError, MirCleanupPlan, MirCleanupScalars, MirUnit};
use bray_mir_construction::MirConstructionCapability;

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
