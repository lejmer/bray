use std::sync::Arc;

use bray_base::shared_slice;
use bray_symbols::TypeId;

use crate::{AsyncStorageCleanupRequirement, StorageCleanupProjection, StorageProtocolCall};

/// Checked cleanup phases and represented members of one substituted semantic type.
///
/// Members include storage hidden from source-level field lookup. A missing decomposition means
/// that only whole-value cleanup has been checked, not that the type has no represented members.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct StorageCleanupType {
    ty: TypeId,
    cleanup: AsyncStorageCleanupRequirement,
    suspends: bool,
    components: Option<Arc<[StorageCleanupProjection]>>,
    release: Option<StorageProtocolCall>,
    requires_whole_value: bool,
    finalizer: Option<crate::LifecycleCallable>,
    completes_without_finalizer: bool,
}

impl StorageCleanupType {
    /// Attaches the exact finalizer selected by the owning body analysis, and whether it has nothing to do for any value.
    pub fn with_finalizer(mut self, finalizer: Option<crate::LifecycleCallable>, always_completes: bool) -> Self {
        self.finalizer = finalizer;
        self.completes_without_finalizer = always_completes;

        self
    }

    /// Whether the type has a finalizer that has nothing to do, so its values end without a call of it.
    pub const fn completes_without_finalizer(&self) -> bool {
        self.completes_without_finalizer
    }

    /// Returns the whole-value finalizer, including its substituted receiver and completion types.
    pub fn finalizer(&self) -> Option<crate::LifecycleCallable> {
        self.finalizer.clone()
    }

    /// Records the independently checked whole-value cleanup requirement.
    pub const fn new(ty: TypeId, cleanup: AsyncStorageCleanupRequirement) -> Self {
        Self {
            ty,
            cleanup,
            suspends: false,
            components: None,
            release: None,
            requires_whole_value: false,
            finalizer: None,
            completes_without_finalizer: false,
        }
    }

    /// Records whether ending a whole value may suspend the frame that ends it.
    pub const fn with_suspension(mut self, suspends: bool) -> Self {
        self.suspends = suspends;

        self
    }

    /// Records all represented components in declaration order and any final policy release.
    /// A declared lifecycle permits decomposition only inside that lifecycle's own receiver.
    pub fn with_components(
        mut self,
        components: impl IntoIterator<Item = StorageCleanupProjection>,
        release: Option<StorageProtocolCall>,
        requires_whole_value: bool,
    ) -> Self {
        self.components = Some(shared_slice(components));
        self.release = release;
        self.requires_whole_value = requires_whole_value;

        self
    }

    /// Returns the substituted semantic type whose storage was checked.
    pub const fn ty(&self) -> TypeId {
        self.ty
    }

    /// Returns the required whole-value cleanup phases.
    pub const fn cleanup(&self) -> AsyncStorageCleanupRequirement {
        self.cleanup
    }

    /// Returns whether ending a whole value may suspend the frame that ends it.
    pub const fn suspends(&self) -> bool {
        self.suspends
    }

    /// Returns the complete checked decomposition, when one was requested.
    pub fn components(&self) -> Option<&[StorageCleanupProjection]> {
        self.components.as_deref()
    }

    /// Returns the release required after cleaning surviving owned target components.
    pub const fn release(&self) -> Option<StorageProtocolCall> {
        self.release
    }

    /// Returns whether a declared lifecycle forbids decomposition outside its receiver.
    pub const fn requires_whole_value(&self) -> bool {
        self.requires_whole_value
    }
}

/// What each storage identity of a unit needs when it leaves its scope, and the cleanup of each type that lowering
/// ends. It follows from types, the storage plan and the unit's lexical scopes.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CheckedStorageCleanup {
    unit: crate::BoundUnitId,
    kind: crate::BoundUnitKind,
    requirements: Arc<[crate::AsyncStorageRequirement]>,
    types: Arc<[StorageCleanupType]>,
}

impl CheckedStorageCleanup {
    /// Creates the cleanup of a unit's storage. The requirements are in identity order, and the types in type order.
    pub fn new(
        unit: crate::BoundUnitId,
        kind: crate::BoundUnitKind,
        requirements: impl Into<Arc<[crate::AsyncStorageRequirement]>>,
        types: impl IntoIterator<Item = StorageCleanupType>,
    ) -> Self {
        let requirements = requirements.into();
        let mut types = types.into_iter().collect::<Vec<_>>();

        types.sort_unstable_by_key(StorageCleanupType::ty);

        assert!(
            requirements.is_sorted_by(|left, right| left.identity() < right.identity()),
            "storage cleanup requirements are in identity order"
        );

        assert!(
            requirements.iter().all(|requirement| {
                requirement.identity().unit() == unit
                    && requirement.owner().is_none_or(|owner| owner.unit() == unit)
                    && requirement
                        .parts()
                        .is_none_or(|parts| parts.iter().all(|part| part.is_valid_for(unit)))
            }) && types.iter().all(|ty| {
                ty.components()
                    .into_iter()
                    .flatten()
                    .all(|projection| projection.is_valid_for(unit))
            }),
            "storage cleanup belongs to {unit:?}"
        );

        Self { unit, kind, requirements, types: types.into() }
    }

    /// Returns the bound unit.
    pub const fn unit(&self) -> crate::BoundUnitId {
        self.unit
    }

    /// Returns the unit category.
    pub const fn kind(&self) -> crate::BoundUnitKind {
        self.kind
    }

    /// Returns whether the cleanup of a type that lowering ends is unknown because of an error in the type.
    pub fn is_recovered(&self) -> bool {
        self.types
            .iter()
            .any(|ty| matches!(ty.cleanup(), AsyncStorageCleanupRequirement::Recovered(_)))
    }

    /// Returns the requirements of the storage identities in identity order.
    pub fn requirements(&self) -> &[crate::AsyncStorageRequirement] {
        &self.requirements
    }

    /// Returns the requirement of one storage identity.
    pub fn requirement(&self, identity: crate::StorageIdentityId) -> Option<&crate::AsyncStorageRequirement> {
        self.requirements
            .binary_search_by_key(&identity, crate::AsyncStorageRequirement::identity)
            .ok()
            .map(|index| &self.requirements[index])
    }

    /// Returns the cleanup of one type, when lowering ends values of it.
    pub fn cleanup_type(&self, ty: TypeId) -> Option<&StorageCleanupType> {
        self.types
            .binary_search_by_key(&ty, StorageCleanupType::ty)
            .ok()
            .map(|index| &self.types[index])
    }
}

#[cfg(test)]
mod tests {
    use super::{CheckedStorageCleanup, StorageCleanupType};
    use crate::{
        AsyncStorageCleanupRequirement, AsyncStorageRequirement, BoundExpressionId, BoundUnitId, BoundUnitKind,
        StorageCleanupProjection, StorageIdentityId, StorageProjection,
    };

    #[test]
    fn storage_cleanup_finds_requirements_and_types() {
        let unit = BoundUnitId::new(7);
        let values = bray_symbols::SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let ty = values
            .intern_type(bray_symbols::TypeData::tuple([]))
            .expect("fixture type must be interned");

        let requirements = [1, 2].map(|slot| {
            AsyncStorageRequirement::new(
                StorageIdentityId::from_storage_slot(unit, slot),
                None,
                false,
                AsyncStorageCleanupRequirement::None,
            )
        });

        let cleanup = CheckedStorageCleanup::new(
            unit,
            BoundUnitKind::CallableBody,
            requirements.clone(),
            [StorageCleanupType::new(
                ty,
                AsyncStorageCleanupRequirement::None,
            )],
        );

        assert_eq!(
            cleanup.requirement(StorageIdentityId::from_storage_slot(unit, 2)),
            Some(&requirements[1])
        );

        assert_eq!(cleanup.requirement(StorageIdentityId::from_storage_slot(unit, 3)), None);

        assert_eq!(
            cleanup.requirement(StorageIdentityId::from_storage_slot(BoundUnitId::new(8), 1)),
            None
        );

        assert_eq!(cleanup.cleanup_type(ty).map(StorageCleanupType::ty), Some(ty));
    }

    #[test]
    #[should_panic(expected = "storage cleanup belongs to")]
    fn storage_cleanup_rejects_parts_of_another_unit() {
        let unit = BoundUnitId::new(7);
        let values = bray_symbols::SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let ty = values
            .intern_type(bray_symbols::TypeData::tuple([]))
            .expect("fixture type must be interned");

        let projection = StorageCleanupProjection::new(
            StorageProjection::Element(BoundExpressionId::from_slot(BoundUnitId::new(8), 1)),
            ty,
            ty,
        );

        let shape = StorageCleanupType::new(ty, AsyncStorageCleanupRequirement::None).with_components(
            [projection],
            None,
            false,
        );

        CheckedStorageCleanup::new(unit, BoundUnitKind::CallableBody, Vec::new(), [shape]);
    }
}
