use std::collections::{BTreeMap, BTreeSet};

use bray_mir_construction::MirConstructionCapability;

use super::prune::prune_cleanup;
use crate::{MirCapacityError, MirTerminatorKind, MirUnit, reconstruct_with_edits};

/// Returns the body that calls enter which don't go through a trait. They have checked what the declaration asserts, so
/// the entry checks go.
///
/// # Errors
///
/// Returns an error when the reduced body does not fit its identity spaces.
pub fn enter_directly(capability: MirConstructionCapability, unit: MirUnit) -> Result<MirUnit, MirCapacityError> {
    if unit.entry_checks().is_empty() {
        return Ok(unit);
    }

    let terminators = unit
        .entry_checks()
        .iter()
        .map(|block| {
            let edge = unit.after_entry_check(*block).expect("the block ends in an entry check");

            (*block, MirTerminatorKind::Goto(edge.clone()))
        })
        .collect::<BTreeMap<_, _>>();

    let (unit, _) = reconstruct_with_edits(capability, &unit, &terminators, &BTreeSet::new(), &BTreeMap::new())?;

    // The predicate calls of the checks go too, because nothing reads their results.
    prune_cleanup(capability, unit, None)
}
