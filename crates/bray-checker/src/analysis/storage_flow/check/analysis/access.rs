use bray_bound_tree::{
    BorrowCapabilityId, Refinement, StorageAccessId, StorageAccessPlan, StorageAccessPurpose, StorageOperationStatus,
    StorageProjection, StorageRelationship,
};
use bray_symbols::BorrowKind;

use super::super::availability::projection_is_available;
use super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{ReachedAccess, borrow_chain_from};
use crate::analysis::storage_flow::model::StorageFlowState;

#[derive(Clone)]
pub(super) enum BorrowConflict {
    Unlocated,
    Borrows(Vec<BorrowCapabilityId>),
}

pub(super) fn overlapping_borrow_conflict<'target>(
    storage: &bray_bound_tree::StoragePlan,
    state: &StorageFlowState,
    access: StorageAccessId,
    targets: Option<(impl Iterator<Item = &'target bray_bound_tree::StorageTarget> + Clone, bool)>,
    requested: BorrowKind,
    authorizing_borrows: &[BorrowCapabilityId],
) -> Option<BorrowConflict> {
    let mut conflicts = Vec::new();

    for active in state.active_borrows.iter().copied() {
        if authorizing_borrows.contains(&active) {
            continue;
        }

        let Some(capability) = storage.borrow_capability(active) else {
            return Some(BorrowConflict::Unlocated);
        };

        if requested == BorrowKind::Shared && capability.kind() == BorrowKind::Shared {
            continue;
        }

        let reached = targets
            .clone()
            .map(|(targets, located)| state.memory.borrow_relationship(active, targets, located));

        let overlaps = match reached {
            Some(StorageRelationship::Disjoint) => false,
            Some(StorageRelationship::Identical) => true,
            // Physical regions can be wider than a checked language loan. The
            // plan still supplies separation between checked capability paths.
            _ => storage.relationship(capability.access(), access) != StorageRelationship::Disjoint,
        };

        if overlaps {
            conflicts.push(active);
        }
    }

    (!conflicts.is_empty()).then_some(BorrowConflict::Borrows(conflicts))
}

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn prepare_formed_borrow(
        &self,
        state: &StorageFlowState,
        plan: StorageAccessPlan,
        loan: BorrowCapabilityId,
        reached: &mut Option<ReachedAccess>,
    ) -> Option<bray_symbols::TypeId> {
        let capability = self.storage.borrow_capability(loan).expect("checked borrow has its capability");

        if capability.occurrence() != Some(plan.occurrence()) {
            return None;
        }

        let source = self
            .storage
            .access(capability.access())
            .expect("checked loan has a source")
            .reached_type();

        let output = self
            .storage
            .access(plan.access())
            .expect("checked loan has its produced type")
            .reached_type();

        let values = self.request.semantic_values();

        let referent = match (values.type_data(source), values.type_data(output)) {
            (
                bray_symbols::TypeData::Borrow { target: source, .. },
                bray_symbols::TypeData::Borrow { target: output, .. },
            ) if source == output => Some(*source),
            _ => None,
        };

        if let Some(mut access) = reached.take() {
            access.loan = access.loan.or(capability.parent());

            if referent.is_some() {
                access = state.memory.reborrow_access(access);
            }

            access.loan = access.loan.filter(|parent| parent.unit() == self.storage.unit());

            // A descriptor produced at the same site can still carry that site's
            // previous capability. Its existing parent can authorize a fresh loan.
            if access.loan == Some(loan) {
                access.loan = state
                    .memory
                    .borrow_ancestors(loan)
                    .and_then(|ancestors| ancestors.first().copied());
            }

            *reached = Some(access);
        }

        Some(referent.unwrap_or(source))
    }

    pub(super) fn borrow_conflict(
        &self,
        state: &StorageFlowState,
        plan: StorageAccessPlan,
        purpose: StorageAccessPurpose,
        reached: Option<&ReachedAccess>,
    ) -> Option<BorrowConflict> {
        let requested = match purpose {
            StorageAccessPurpose::Borrow(kind) => Some(kind),
            StorageAccessPurpose::Write | StorageAccessPurpose::Move | StorageAccessPurpose::Assignment => {
                Some(BorrowKind::Mutable)
            }
            StorageAccessPurpose::Read
            | StorageAccessPurpose::Initialize
            | StorageAccessPurpose::Copy
            | StorageAccessPurpose::ValueTransfer => Some(BorrowKind::Shared),
            StorageAccessPurpose::Member
            | StorageAccessPurpose::Index
            | StorageAccessPurpose::Slice
            | StorageAccessPurpose::Projection => None,
        };

        let requested = requested?;

        let access = self.operation_access(plan, purpose);

        let created_borrow = self.storage.borrow_for_plan(plan);
        let authority = self.authorizing_borrow(state, plan, purpose, reached)?;

        let Some(authorizing_borrows) = borrow_chain_from(self.storage, Some(&state.memory), authority) else {
            return Some(BorrowConflict::Unlocated);
        };

        let inactive_authorizing_borrows = authorizing_borrows
            .iter()
            .copied()
            .filter(|borrow| Some(*borrow) != created_borrow && !state.active_borrows.contains(borrow))
            .collect::<Vec<_>>();

        if !inactive_authorizing_borrows.is_empty() {
            return Some(BorrowConflict::Borrows(inactive_authorizing_borrows));
        }

        let targets = reached
            .map(|access| &access.address)
            .filter(|address| !address.is_unknown() && !address.is_displaced())
            .map(|address| (address.targets.iter(), address.has_values()));

        overlapping_borrow_conflict(self.storage, state, access, targets, requested, &authorizing_borrows)
    }

    /// The loan that authorizes one planned access. A planned loan derived from the
    /// reached loan keeps its own identity. `None` means the access is unplanned.
    pub(super) fn authorizing_borrow(
        &self,
        state: &StorageFlowState,
        plan: StorageAccessPlan,
        purpose: StorageAccessPurpose,
        reached: Option<&ReachedAccess>,
    ) -> Option<Option<BorrowCapabilityId>> {
        let authority = match purpose {
            StorageAccessPurpose::Borrow(_) => plan.access(),
            _ => self.operation_access(plan, purpose),
        };

        let planned = self.storage.access(authority)?.root().borrow_capability();

        let actual = reached
            .and_then(|access| access.loan)
            .filter(|loan| loan.unit() == self.storage.unit());

        let created_borrow = self.storage.borrow_for_plan(plan);

        Some(match (planned, actual) {
            (Some(planned), Some(actual))
                if created_borrow != Some(planned)
                    && state
                        .memory
                        .borrow_ancestors(planned)
                        .is_some_and(|ancestors| ancestors.contains(&actual)) =>
            {
                Some(planned)
            }
            (_, Some(actual)) => Some(actual),
            (planned, None) => planned,
        })
    }

    pub(super) fn operation_access(&self, plan: StorageAccessPlan, purpose: StorageAccessPurpose) -> StorageAccessId {
        match purpose {
            StorageAccessPurpose::Borrow(_) => {
                crate::storage::borrowed_access(self.storage, plan).unwrap_or_else(|| plan.access())
            }
            StorageAccessPurpose::Read
            | StorageAccessPurpose::Write
            | StorageAccessPurpose::Initialize
            | StorageAccessPurpose::Assignment
            | StorageAccessPurpose::Copy
            | StorageAccessPurpose::Move
            | StorageAccessPurpose::ValueTransfer
            | StorageAccessPurpose::Member
            | StorageAccessPurpose::Index
            | StorageAccessPurpose::Slice
            | StorageAccessPurpose::Projection => plan.access(),
        }
    }

    pub(super) fn retained_borrow_value(
        &self,
        state: &StorageFlowState,
        access: StorageAccessId,
    ) -> Option<BorrowCapabilityId> {
        let access = self.storage.access(access)?;

        if !access.projections().is_empty() || !self.type_is_borrow(access.reached_type()) {
            return None;
        }

        let borrow = access.root().borrow_capability()?;

        (state.definitely_active_borrows.contains(&borrow) && state.memory.has_borrow(borrow)).then_some(borrow)
    }

    pub(super) fn type_is_borrow(&self, ty: bray_symbols::TypeId) -> bool {
        let data = self.request.semantic_values().type_data(ty);

        matches!(data, bray_symbols::TypeData::Borrow { .. })
    }

    /// Returns why the refinements do not prove that the accessed storage is active.
    pub(super) fn inactive_access_status<'refinements>(
        &self,
        state: &StorageFlowState,
        access: StorageAccessId,
        refinements: impl Iterator<Item = &'refinements Refinement> + Clone,
    ) -> Option<StorageOperationStatus> {
        let Some(projections) = self.storage.resolved_projections(access) else {
            return Some(StorageOperationStatus::InactiveProjection);
        };

        for (depth, projection) in projections.iter().enumerate() {
            if !projection_is_available(self.storage, access, *projection, depth, refinements.clone())
                && !self.borrow_establishes_projection(state, access, depth)
            {
                return Some(match projection {
                    StorageProjection::ActiveUnionPayloadField { .. } => StorageOperationStatus::InactiveUnionPayload,
                    _ => StorageOperationStatus::InactiveProjection,
                });
            }
        }

        None
    }

    fn borrow_establishes_projection(&self, state: &StorageFlowState, access: StorageAccessId, depth: usize) -> bool {
        self.borrow_chain(access).is_some_and(|chain| {
            chain.into_iter().any(|borrow| {
                if !state.definitely_active_borrows.contains(&borrow) {
                    return false;
                }

                let capability = self
                    .storage
                    .borrow_capability(borrow)
                    .expect("a checked borrow chain retains its capabilities");

                // The reached payload cannot outlive or replace an enclosing
                // nullable or union while its checked borrow remains live.
                self.storage.access_contains(capability.access(), access)
                    && self
                        .storage
                        .resolved_projections(capability.access())
                        .is_some_and(|path| depth < path.len())
            })
        })
    }

    pub(super) fn borrow_chain(&self, access: StorageAccessId) -> Option<Vec<BorrowCapabilityId>> {
        borrow_chain_from(self.storage, None, self.storage.access(access)?.root().borrow_capability())
    }
}
