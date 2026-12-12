use bray_bound_tree::{StorageCleanupProjectionKind, StorageCleanupType};
use bray_ir::{MirCapacityError, MirCleanupPlan, MirCleanupScalars, MirProjection, MirUnit};
use bray_mir_construction::MirConstructionCapability;

use super::projection::static_projection_kind;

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

/// Returns the fields and tuple elements of a value of a cleanup type. When a value is partly moved, cleanup
/// elaboration ends each of these parts that still holds a value.
pub fn elaborated_cleanup_parts(shape: &StorageCleanupType) -> Vec<MirProjection> {
    shape
        .components()
        .unwrap_or_default()
        .iter()
        .filter_map(|component| {
            let StorageCleanupProjectionKind::Component(projection) = component.projection() else {
                return None;
            };

            let kind = static_projection_kind(projection)?;

            Some(MirProjection::new(kind, component.source_type(), component.result_type()))
        })
        .collect()
}
