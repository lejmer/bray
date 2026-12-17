use std::collections::BTreeMap;

use crate::{
    AsyncStorageCleanupRequirement, AsyncStorageExitDisposition, AsyncStorageExitRecoveryCause,
    CheckedDependencyContracts, StorageAccessId,
    StorageCleanupSchedule, StoragePlan,
};

impl CheckedDependencyContracts {
    /// Prepares runtime order selection for reached paths with conflicting orders.
    pub fn conditional_cleanup_schedule(
        &self,
        storage: &StoragePlan,
        mut accesses: Vec<StorageAccessId>,
    ) -> StorageCleanupSchedule {
        let root = |access| {
            storage
                .root_identity(access)
                .expect("selected cleanup access retains its owner")
        };

        accesses.sort_unstable_by_key(|access| std::cmp::Reverse(root(*access)));

        let consumers = accesses
            .iter()
            .map(|access| {
                self.lifecycle_consumers
                    .get(&root(*access))
                    .into_iter()
                    .flat_map(|owners| accesses.iter().copied().filter(|candidate| owners.contains(&root(*candidate))))
                    .collect::<std::sync::Arc<[_]>>()
            })
            .collect();

        StorageCleanupSchedule::Conditional { priority: accesses.into(), consumers }
    }

    /// Orders lifecycle consumers before the storage they depend on.
    ///
    /// Input order breaks ties between independent values. Guarded requirements are retained
    /// conservatively until cleanup has a representation for their runtime conditions.
    /// Returns an access with no storage root or participating in a cycle when no complete order exists.
    pub fn lifecycle_order(
        &self,
        storage: &StoragePlan,
        accesses: Vec<StorageAccessId>,
    ) -> Result<Vec<StorageAccessId>, StorageAccessId> {
        if accesses.len() < 2 || self.lifecycle_consumers.is_empty() {
            if let Some(&access) = accesses.iter().find(|&&access| storage.root_identity(access).is_none()) {
                return Err(access);
            }

            return Ok(accesses);
        }

        let mut remaining = Vec::with_capacity(accesses.len());
        let mut pending = BTreeMap::<_, usize>::new();

        for access in accesses {
            let identity = storage.root_identity(access).ok_or(access)?;

            remaining.push((access, identity));
            *pending.entry(identity).or_default() += 1;
        }

        let mut ordered = Vec::with_capacity(remaining.len());

        while !remaining.is_empty() {
            let next = remaining.iter().position(|(_, identity)| {
                self.lifecycle_consumers
                    .get(identity)
                    .is_none_or(|required| !required.iter().any(|consumer| pending.contains_key(consumer)))
            });

            let Some(next) = next else {
                return Err(remaining[0].0);
            };

            let (access, identity) = remaining.remove(next);

            let remaining_accesses = pending.get_mut(&identity).expect("selected access has a pending root");

            *remaining_accesses -= 1;

            if *remaining_accesses == 0 {
                pending.remove(&identity);
            }

            ordered.push(access);
        }

        Ok(ordered)
    }
}

impl crate::AsyncStorageRequirement {
    /// Derives the exit disposition from independently checked ownership, shape, and flow.
    pub fn exit_disposition<'path>(
        &self,
        storage: &StoragePlan,
        scope: crate::StorageScope,
        fully_moved: bool,
        mut moved: impl Iterator<Item = &'path crate::StoragePath>,
        definitely_absent: impl Iterator<Item = &'path crate::StoragePath> + Clone,
    ) -> AsyncStorageExitDisposition {
        let abandons_transfer = matches!(scope, crate::StorageScope::AbandonedTransfer { value, .. }
            if value == self.identity());

        if fully_moved || !abandons_transfer && (self.owner() != Some(scope) || self.transfers()) {
            return AsyncStorageExitDisposition::NoCleanup;
        }

        if self.parts().is_some_and(|parts| {
            parts.iter().all(|part| {
                definitely_absent
                    .clone()
                    .any(|access| access.root == self.identity() && part.is_fully_moved_by(&access.projections))
            })
        }) {
            return AsyncStorageExitDisposition::NoCleanup;
        }

        let is_partial = moved.any(|access| access.root == self.identity() && !access.projections.is_empty());

        if is_partial && self.parts().is_none() {
            return match self.cleanup() {
                AsyncStorageCleanupRequirement::Recovered(cause) => AsyncStorageExitDisposition::Recovered(cause),
                AsyncStorageCleanupRequirement::None => AsyncStorageExitDisposition::NoCleanup,
                AsyncStorageCleanupRequirement::Cleanup(_) => {
                    AsyncStorageExitDisposition::Recovered(AsyncStorageExitRecoveryCause::UnavailablePartialCleanup)
                }
            };
        }

        match self.cleanup() {
            AsyncStorageCleanupRequirement::None => AsyncStorageExitDisposition::NoCleanup,
            AsyncStorageCleanupRequirement::Cleanup(phases) => match storage.root_access(self.identity()) {
                Some(access) => AsyncStorageExitDisposition::Cleanup { access, phases },
                None => AsyncStorageExitDisposition::Recovered(AsyncStorageExitRecoveryCause::UnavailableRootAccess),
            },
            AsyncStorageCleanupRequirement::Recovered(cause) => AsyncStorageExitDisposition::Recovered(cause),
        }
    }
}
