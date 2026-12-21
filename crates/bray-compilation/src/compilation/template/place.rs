use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpressionId, StorageAccessId, StorageAccessPurpose, StorageAccessRoot, StorageBinding, StoragePath,
};
use bray_symbols::{BorrowKind, TypeData};

use super::build::SourceTemplateBuilder;
use crate::fact::FactQueryError;

impl SourceTemplateBuilder<'_, '_, '_> {
    /// Returns the local inline storage that a planned access reaches, following a borrow to the storage it was taken from.
    ///
    /// A borrow parameter names its referent, which a template holds as the parameter's state.
    pub(super) fn access_path(&self, access: StorageAccessId) -> Option<StoragePath> {
        let record = self.storage.access(access).expect("planned template access exists");

        if !StoragePath::inline_projections(record.projections()) {
            return None;
        }

        let base = match record.root() {
            StorageAccessRoot::Storage(root) => StoragePath { root, projections: std::sync::Arc::from([]) },
            StorageAccessRoot::Borrow(capability) | StorageAccessRoot::BorrowedStorage { capability, .. } => {
                let capability = self
                    .storage
                    .borrow_capability(capability)
                    .expect("planned template borrow exists");

                match capability.entry_binding() {
                    Some(target) => StoragePath {
                        root: match self.storage.binding(target)? {
                            StorageBinding::Identity(root) => root,
                            StorageBinding::Access(access) => self.storage.root_identity(access)?,
                        },
                        projections: std::sync::Arc::from([]),
                    },
                    None => self.access_path(capability.access())?,
                }
            }
            StorageAccessRoot::OwnedIndirection { .. } | StorageAccessRoot::Recovery(_) => return None,
        };

        Some(StoragePath {
            root: base.root,
            projections: base.projections.iter().chain(record.projections()).copied().collect(),
        })
    }

    /// Returns the storage that the mutable borrow made at `expression` reaches.
    pub(super) fn borrowed_path(&self, expression: BoundExpressionId) -> Result<Option<StoragePath>, FactQueryError> {
        self.purpose_path(expression, StorageAccessPurpose::Borrow(BorrowKind::Mutable))
    }

    /// Returns the storage that the assignment `assignment` writes.
    pub(super) fn assignment_path(&self, assignment: BoundExpressionId) -> Result<Option<StoragePath>, FactQueryError> {
        self.purpose_path(assignment, StorageAccessPurpose::Write)
    }

    fn purpose_path(
        &self,
        expression: BoundExpressionId,
        purpose: StorageAccessPurpose,
    ) -> Result<Option<StoragePath>, FactQueryError> {
        let path = self
            .storage
            .node_plans(expression.into())
            .filter(|plan| plan.purpose() == purpose)
            .find_map(|plan| self.access_path(plan.access()));

        Ok(match path {
            Some(path) if !self.crosses_mutable_borrow(&path)? => Some(path),
            _ => None,
        })
    }

    /// Whether a path reaches a value that stores a mutable borrow. The storage behind that borrow isn't on the path.
    fn crosses_mutable_borrow(&self, path: &StoragePath) -> Result<bool, FactQueryError> {
        let mut ty = match self.state_values.get(&path.root) {
            Some(value) => self.nodes[usize::try_from(value.raw()).expect("checked owner fits host")].ty(),
            None => self
                .storage
                .storage_type(path.root)
                .expect("a planned storage origin has its type"),
        };

        let is_mutable_borrow = |ty| {
            matches!(
                self.context.semantic_values().type_data(ty),
                TypeData::Borrow { kind: BorrowKind::Mutable, .. }
            )
        };

        for projection in path.projections.iter() {
            if is_mutable_borrow(ty) {
                return Ok(true);
            }

            ty = self.projected_type(ty, *projection)?;
        }

        Ok(is_mutable_borrow(ty))
    }
}
