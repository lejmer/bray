use bray_bound_tree::{
    Refinement, StorageAccessId, StorageAccessPlan, StorageAccessPurpose, StorageBinding, StorageOperationStatus,
    StorageRelationship,
};

use crate::CheckerRequestContext;

use crate::analysis::storage_flow::memory::ReachedAccess;
use crate::analysis::storage_flow::model::StorageFlowState;

use super::collector::StorageFlowCollector;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn operation_status<'refinements>(
        &self,
        state: &StorageFlowState,
        plan: StorageAccessPlan,
        purpose: StorageAccessPurpose,
        refinements: impl Iterator<Item = &'refinements Refinement> + Clone,
        targets: Option<&ReachedAccess>,
    ) -> StorageOperationStatus {
        let Some(access) = self.storage.access(plan.access()) else {
            return StorageOperationStatus::Recovered;
        };

        if access.is_recovered() || self.refinements.is_recovered() {
            return StorageOperationStatus::Recovered;
        }

        if !self.pattern_establishes_projection(plan.access())
            && let Some(status) = self.inactive_access_status(state, plan.access(), refinements.clone())
        {
            return status;
        }

        let Some(root) = self.storage.root_identity(plan.access()) else {
            return StorageOperationStatus::Recovered;
        };

        let requires_value = matches!(
            purpose,
            StorageAccessPurpose::Read
                | StorageAccessPurpose::Copy
                | StorageAccessPurpose::Move
                | StorageAccessPurpose::Borrow(_)
        );

        let pattern_establishes_projection = self.pattern_establishes_projection(plan.access());

        if requires_value && !pattern_establishes_projection && self.was_moved(state, plan.access()) {
            return StorageOperationStatus::Moved;
        }

        if requires_value
            && !pattern_establishes_projection
            && self.retained_borrow_value(state, plan.access()).is_none()
            && !state.initialization.is_initialized(root)
            && !state.observed_pattern_bindings.contains(&root)
        {
            return StorageOperationStatus::Uninitialized;
        }

        if self.borrow_conflicts(state, plan, purpose, targets) {
            return StorageOperationStatus::ConflictingBorrow;
        }

        if purpose == StorageAccessPurpose::Copy && !self.storage.copyable_types().contains(&access.reached_type()) {
            return StorageOperationStatus::NotCopyable;
        }

        StorageOperationStatus::Valid
    }

    fn pattern_establishes_projection(&self, access: StorageAccessId) -> bool {
        let source_is_pattern = |access: StorageAccessId| {
            self.storage.access(access).is_some_and(|access| {
                matches!(
                    access.source().syntax().syntax_kind(),
                    bray_syntax::SyntaxKind::IrrefutablePattern
                        | bray_syntax::SyntaxKind::IrrefutablePatternEntry
                        | bray_syntax::SyntaxKind::CasePattern
                        | bray_syntax::SyntaxKind::CasePatternEntry
                )
            })
        };

        source_is_pattern(access)
            || self.storage.bindings().iter().any(|(_, binding)| {
                let StorageBinding::Access(binding) = binding else {
                    return false;
                };

                source_is_pattern(*binding)
                    && self.storage.relationship(*binding, access) == StorageRelationship::Identical
            })
    }

    fn was_moved(&self, state: &StorageFlowState, access: StorageAccessId) -> bool {
        let logical = self.storage.logical_path(access);

        let retained = self
            .retained_borrow_value(state, access)
            .and_then(|borrow| state.memory.borrow_regions(borrow));

        state.initialization.moves(None).any(|(moved, origins)| {
            origins.iter().any(|(_, ty)| {
                // Moving a borrow transfers its slot, not the storage it reaches.
                let relationship = if self.type_is_borrow(*ty) {
                    let descriptor = crate::analysis::storage_flow::memory::Target::storage(moved.clone());

                    // A formed loan retains its reached storage after its source descriptor retires.
                    // Use the captured physical bounds, never the retired descriptor's logical path.
                    if retained.as_ref().is_some_and(|targets| {
                        !targets.is_empty()
                            && targets.iter().all(|target| {
                                state.memory.target_relationship(target, &descriptor) == StorageRelationship::Disjoint
                            })
                    }) {
                        StorageRelationship::Disjoint
                    } else {
                        logical.map_or(StorageRelationship::Error, |path| path.relationship(moved))
                    }
                } else {
                    self.storage.relationship_to_path(access, moved)
                };

                relationship != StorageRelationship::Disjoint
            })
        })
    }
}
