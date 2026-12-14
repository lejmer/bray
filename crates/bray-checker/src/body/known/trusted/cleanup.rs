use bray_ir::{
    MirBlockId, MirCleanupState, MirOperand, MirOperation, MirOperationKind, MirPlace, MirStorageId, MirTerminatorKind,
};
use bray_symbols::{ConstantValueId, ConstantValueKind};

use super::flow::EvidenceFlow;
use super::model::Standing;
use crate::constant::integer_to_usize;

/// The states of a collection that say that one of its calls didn't complete.
const FAILURES: [MirCleanupState; 2] = [MirCleanupState::Cancelled, MirCleanupState::Panicked];

impl EvidenceFlow<'_, '_> {
    /// Follows the collections that the calls of a cleanup report into.
    ///
    /// Cleanup goes on after a call that panics, so what its calls promise waits for the state of the collection. An
    /// operation that ends a value names the collection of the calls that the end makes.
    pub(super) fn collect(&self, standing: &mut Standing, operation: &MirOperation) {
        if standing.waiting.is_empty() {
            return;
        }

        if let Some(collection) = operation.kind().cleanup_collection() {
            let state = whole_storage(collection.state());

            for waiting in standing.waiting.values_mut().filter(|waiting| waiting.is_none()) {
                *waiting = state;
            }
        }

        if let MirOperationKind::Store { destination, value, .. } = operation.kind()
            && !self.keeps_failure(value)
        {
            let Standing { evidence, waiting, .. } = standing;

            // A collection that starts again says nothing about the calls from before.
            waiting.retain(|id, state| {
                let is_lost = state.is_some_and(|state| state == destination.storage());

                if is_lost {
                    evidence.insert(*id, None);
                }

                !is_lost
            });
        }
    }

    /// Establishes what the calls of a cleanup promise on an edge that only a cleanup without a failure takes.
    pub(super) fn complete_cleanup(&self, standing: &mut Standing, from: MirBlockId, to: MirBlockId) {
        if standing.waiting.is_empty() {
            return;
        }

        let MirTerminatorKind::Switch {
            discriminant: MirOperand::Copy(state),
            cases,
            otherwise,
        } = self.conditions.premises.block(from).terminator().kind()
        else {
            return;
        };

        let leads_here = |failure: &MirCleanupState| {
            let selected = cases.iter().find(|case| self.is_state(case.value(), *failure));

            selected.map_or(otherwise, |case| case.edge()).target() == to
        };

        if let Some(state) = whole_storage(state)
            && !FAILURES.iter().any(leads_here)
        {
            standing.waiting.retain(|_, waiting| *waiting != Some(state));
        }
    }

    /// Whether a collection that gets a new state still says that an earlier call failed. Cleanup retains incidents only
    /// in a collection without a failure.
    fn keeps_failure(&self, state: &MirOperand) -> bool {
        let MirOperand::Constant { value, .. } = state else {
            return false;
        };

        FAILURES
            .iter()
            .chain(&[MirCleanupState::Incidents])
            .any(|state| self.is_state(*value, *state))
    }

    fn is_state(&self, value: ConstantValueId, state: MirCleanupState) -> bool {
        let value = self.conditions.premises.constants.shared_constant_value_data(value);

        match value.kind() {
            ConstantValueKind::Integer(value) => {
                integer_to_usize(value).is_some_and(|value| u32::try_from(value) == Ok(state.code()))
            }
            _ => false,
        }
    }
}

fn whole_storage(place: &MirPlace) -> Option<MirStorageId> {
    place.projections().is_empty().then(|| place.storage())
}
