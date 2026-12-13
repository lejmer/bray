use super::core::StorageFlowCollector;
use crate::CheckerRequestContext;

impl<C> StorageFlowCollector<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn retained_borrow_access(
        &self,
        slot: &bray_bound_tree::StoragePath,
        origin: &crate::analysis::storage_flow::memory::Origin,
        ty: bray_symbols::TypeId,
    ) -> crate::CheckerQueryResult<Option<bray_bound_tree::StorageAccessId>, C::UpstreamError> {
        let crate::analysis::storage_flow::memory::Origin::Storage(path) = origin else {
            return Ok(None);
        };

        let identity = self.storage.identity(path.root).expect("reference target has planned storage");

        if identity.borrows_input_storage(self.request.unit().key().kind()) {
            return Ok(None);
        }

        let access = path
            .access_id(self.storage)
            .or_else(|| self.storage.root_access(path.root))
            .expect("retained reference has an evaluated source storage access");

        if self.storage.borrow_reaches_external_storage(access) || self.has_permanent_literal_storage(access) {
            return Ok(None);
        }

        Ok((self.reference_kind(slot, ty)? == Some(bray_symbols::DependencyReferenceKind::Borrow)).then_some(access))
    }

    fn has_permanent_literal_storage(&self, access: bray_bound_tree::StorageAccessId) -> bool {
        self.storage
            .root_identity(access)
            .and_then(|root| self.storage.identity(root))
            .is_some_and(|identity| identity.has_permanent_literal_storage(self.request.view()))
    }
}
