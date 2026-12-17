use bray_bound_tree::{
    BoundExpressionId, StorageAccessId, StorageAccessPurpose, StorageAccessRoot, StorageBinding, StorageBindingTarget,
    StoragePath,
};
use bray_symbols::SymbolOrdinal;

use super::build::SourceTemplateBuilder;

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

    /// Returns the storage that the mutable input `ordinal` of the call `call` reaches.
    pub(super) fn input_path(&self, call: BoundExpressionId, ordinal: SymbolOrdinal) -> Option<StoragePath> {
        self.binding_path(StorageBindingTarget::InvocationInput { expression: call, ordinal })
    }

    /// Returns the storage that the assignment `assignment` writes.
    pub(super) fn assignment_path(&self, assignment: BoundExpressionId) -> Option<StoragePath> {
        self.storage
            .node_plans(assignment.into())
            .filter(|plan| plan.purpose() == StorageAccessPurpose::Write)
            .find_map(|plan| self.access_path(plan.access()))
    }

    fn binding_path(&self, target: StorageBindingTarget) -> Option<StoragePath> {
        match self.storage.binding(target)? {
            StorageBinding::Identity(root) => Some(StoragePath { root, projections: std::sync::Arc::from([]) }),
            StorageBinding::Access(access) => self.access_path(access),
        }
    }
}
