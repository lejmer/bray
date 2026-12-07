use bray_bound_tree::{
    BorrowCapabilityId, BoundExpressionId, Refinement, StorageAccessId, StorageAccessPlan, StorageAccessPurpose,
    StorageBinding, StorageOperationStatus, StorageRelationship,
};

use crate::CheckerRequestContext;

use crate::analysis::storage_flow::memory::ReachedAccess;
use crate::analysis::storage_flow::model::StorageFlowState;

use super::super::access::BorrowConflict;
use super::collector::StorageFlowCollector;

pub(super) struct StorageOperationOutcome {
    pub(super) status: StorageOperationStatus,
    pub(super) origin: Option<StorageOperationOrigin>,
}

pub(super) enum StorageOperationOrigin {
    Borrows(Vec<BorrowCapabilityId>),
    Moves(Vec<BoundExpressionId>),
}

impl StorageOperationOutcome {
    fn status(status: StorageOperationStatus) -> Self {
        Self { status, origin: None }
    }

    fn borrow_conflict(conflict: BorrowConflict) -> Self {
        let origin = match conflict {
            BorrowConflict::Unlocated => None,
            BorrowConflict::Borrows(borrows) => Some(StorageOperationOrigin::Borrows(borrows)),
        };

        Self {
            status: StorageOperationStatus::ConflictingBorrow,
            origin,
        }
    }

    fn moved(origins: Vec<BoundExpressionId>) -> Self {
        Self {
            status: StorageOperationStatus::Moved,
            origin: Some(StorageOperationOrigin::Moves(origins)),
        }
    }
}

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
    ) -> StorageOperationOutcome {
        let Some(access) = self.storage.access(plan.access()) else {
            return StorageOperationOutcome::status(StorageOperationStatus::Recovered);
        };

        if access.is_recovered() || self.refinements.is_recovered() {
            return StorageOperationOutcome::status(StorageOperationStatus::Recovered);
        }

        if !self.pattern_establishes_projection(plan.access())
            && let Some(status) = self.inactive_access_status(state, plan.access(), refinements.clone())
        {
            return StorageOperationOutcome::status(status);
        }

        let Some(root) = self.storage.root_identity(plan.access()) else {
            return StorageOperationOutcome::status(StorageOperationStatus::Recovered);
        };

        let requires_value = matches!(
            purpose,
            StorageAccessPurpose::Read
                | StorageAccessPurpose::Copy
                | StorageAccessPurpose::Move
                | StorageAccessPurpose::Borrow(_)
        );

        let pattern_establishes_projection = self.pattern_establishes_projection(plan.access());

        if requires_value && !pattern_establishes_projection {
            let origins = self.moved_origins(state, plan.access());

            if !origins.is_empty() {
                return StorageOperationOutcome::moved(origins);
            }
        }

        if requires_value
            && !pattern_establishes_projection
            && self.retained_borrow_value(state, plan.access()).is_none()
            && !state.initialization.is_initialized(root)
            && !state.observed_pattern_bindings.contains(&root)
        {
            return StorageOperationOutcome::status(StorageOperationStatus::Uninitialized);
        }

        let operation_access = self.operation_access(plan, purpose);

        if purpose == StorageAccessPurpose::Move
            && self.access_uses_borrow(operation_access)
            && !self.type_is_borrow(access.reached_type())
        {
            return StorageOperationOutcome::status(StorageOperationStatus::MissingOwnership);
        }

        if let Some(conflict) = self.borrow_conflict(state, plan, purpose, targets) {
            return StorageOperationOutcome::borrow_conflict(conflict);
        }

        if let Some(authority_access) = self.input.mutation_authority_access(plan, purpose, self.storage)
            && (!self.has_mutation_authority(authority_access) || !self.input.fields_allow_mutation(authority_access))
        {
            return StorageOperationOutcome::status(StorageOperationStatus::MissingMutationAuthority);
        }

        if purpose == StorageAccessPurpose::Copy && !self.storage.copyable_types().contains(&access.reached_type()) {
            return StorageOperationOutcome::status(StorageOperationStatus::NotCopyable);
        }

        StorageOperationOutcome::status(StorageOperationStatus::Valid)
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

    fn moved_origins(&self, state: &StorageFlowState, access: StorageAccessId) -> Vec<BoundExpressionId> {
        let logical = self.storage.logical_path(access);

        let retained = self
            .retained_borrow_value(state, access)
            .and_then(|borrow| state.memory.borrow_regions(borrow));

        let mut origins = state
            .initialization
            .moves(None)
            .flat_map(|(moved, origins)| {
                origins.iter().filter_map(|(origin, ty)| {
                    // Moving a borrow transfers its slot, not the storage it reaches.
                    let relationship = if self.type_is_borrow(*ty) {
                        let descriptor = crate::analysis::storage_flow::memory::Target::storage(moved.clone());

                        // A formed loan retains its reached storage after its source descriptor retires.
                        // Use the captured physical bounds, never the retired descriptor's logical path.
                        if retained.as_ref().is_some_and(|targets| {
                            !targets.is_empty()
                                && targets.iter().all(|target| {
                                    state.memory.target_relationship(target, &descriptor)
                                        == StorageRelationship::Disjoint
                                })
                        }) {
                            StorageRelationship::Disjoint
                        } else {
                            logical.map_or(StorageRelationship::Error, |path| path.relationship(moved))
                        }
                    } else {
                        self.storage.relationship_to_path(access, moved)
                    };

                    (relationship != StorageRelationship::Disjoint).then_some(*origin)
                })
            })
            .collect::<Vec<_>>();

        origins.sort_unstable();
        origins.dedup();

        origins
    }
}
