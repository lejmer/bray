use bray_bound_tree::StorageAccessId;

use super::super::flow::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionPlace};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn cleanup_preserves_inputs(
        &self,
        state: &ExecutionState,
        access: StorageAccessId,
    ) -> bool {
        let ty = self
            .storage
            .access(access)
            .expect("cleanup retains its checked storage access")
            .reached_type();

        let place = ExecutionPlace::storage(self.storage, access);

        if place.as_ref().is_some_and(|place| state.current.is_subtree_absent(place)) {
            return true;
        }

        let value = place.and_then(|place| place.value_in(&state.current));

        match crate::representation::type_representation(self.request, ty) {
            Some(bray_compiler_known::RepresentationRole::Future) => {
                self.storage.logical_path(access).is_some_and(|path| {
                    self.inactive_future_captures(state, ty, path)
                        .is_some_and(|captures| captures.is_empty())
                })
            }
            Some(bray_compiler_known::RepresentationRole::String) => {
                // Materialized string constants have static backing and no reference-counted owner.
                matches!(value.as_ref().map(ExecutionCondition::kind), Some(crate::ExecutionConditionKind::Literal(value))
                    if matches!(value.kind(), bray_symbols::ConstantValueKind::String(_)))
            }
            _ => false,
        }
    }
}
