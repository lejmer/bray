use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::{
    BorrowCapabilityId, BoundUnitId, BoundUnitKind, PlannedBorrowCapability, StorageAccess, StorageAccessId,
    StorageAccessPlan, StorageAccessPurpose, StorageAlternative, StorageAlternativeId, StorageBinding,
    StorageBindingTarget, StorageIdentity, StorageIdentityId, StoragePlan,
};
use bray_symbols::{BorrowKind, StaticReferenceSelection, TypeId};

/// A contract violation that prevents construction of one storage plan.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StoragePlanBuildError {
    /// A record or relationship belongs to another bound unit.
    ForeignUnit,
    /// A dense unit-local identity exceeded the supported slot range.
    CapacityExceeded,
    /// A relationship references a storage identity that was not established.
    MissingIdentity,
    /// A relationship references a storage access that was not established.
    MissingAccess,
    /// A relationship references a borrow capability that was not established.
    MissingBorrowCapability,
    /// A semantic identity was associated more than once.
    DuplicateBinding,
    /// A semantic identity was associated with an incompatible storage origin.
    BindingIdentityMismatch,
}

/// Builds one validated immutable storage plan.
pub struct StoragePlanBuilder {
    pub(super) unit: BoundUnitId,
    pub(super) kind: BoundUnitKind,
    pub(super) identities: Vec<StorageIdentity>,
    pub(super) static_slots: BTreeMap<Arc<StaticReferenceSelection>, StorageIdentityId>,
    pub(super) temporaries: BTreeMap<crate::BoundExpressionId, StorageIdentityId>,
    pub(super) value_slots: BTreeMap<crate::BoundExpressionId, StorageIdentityId>,
    pub(super) value_consumptions:
        BTreeMap<(crate::BoundExecutionSite, crate::StorageValueConsumptionPhase), BTreeSet<crate::StoragePath>>,
    pub(super) identity_types: BTreeMap<StorageIdentityId, TypeId>,
    pub(super) owned_borrows: BTreeMap<(TypeId, BorrowKind), crate::StorageProtocolCall>,
    pub(super) raw_places: BTreeMap<(TypeId, crate::RawPlaceAccess), (bray_symbols::CallableInstanceData, TypeId)>,
    pub(super) accesses: Vec<StorageAccess>,
    pub(super) alternatives: Vec<StorageAlternative>,
    pub(super) borrow_capabilities: Vec<PlannedBorrowCapability>,
    pub(super) bindings: BTreeMap<StorageBindingTarget, StorageBinding>,
    pub(super) plans: Vec<StorageAccessPlan>,
    pub(super) planned_accesses: BTreeSet<(
        crate::BoundExecutionSite,
        crate::BoundExpressionId,
        StorageAccessPurpose,
        StorageAccessId,
    )>,
}

impl StoragePlanBuilder {
    /// Starts a storage plan for one exact bound unit.
    pub fn new(unit: BoundUnitId, kind: BoundUnitKind) -> Self {
        Self {
            unit,
            kind,
            identities: Vec::new(),
            static_slots: BTreeMap::new(),
            temporaries: BTreeMap::new(),
            value_slots: BTreeMap::new(),
            value_consumptions: BTreeMap::new(),
            identity_types: BTreeMap::new(),
            owned_borrows: BTreeMap::new(),
            raw_places: BTreeMap::new(),
            accesses: Vec::new(),
            alternatives: Vec::new(),
            borrow_capabilities: Vec::new(),
            bindings: BTreeMap::new(),
            plans: Vec::new(),
            planned_accesses: BTreeSet::new(),
        }
    }

    /// Adds one persistent storage origin.
    pub fn push_identity(&mut self, identity: StorageIdentity) -> Result<StorageIdentityId, StoragePlanBuildError> {
        if !identity.is_valid_for(self.unit) {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        if let StorageIdentity::Static(selection) = &identity
            && let Some(id) = self.static_slots.get(selection)
        {
            return Ok(*id);
        }

        let slot = next_slot(self.identities.len())?;
        let id = StorageIdentityId::from_storage_slot(self.unit, slot);

        match &identity {
            StorageIdentity::Static(selection) => {
                self.static_slots.insert(Arc::clone(selection), id);
            }
            StorageIdentity::Temporary(expression) => {
                self.temporaries.entry(*expression).or_insert(id);
            }
            _ => {}
        }

        self.identities.push(identity);

        Ok(id)
    }

    /// Registers the actual value slot produced by one runtime expression.
    pub fn set_value_slot(
        &mut self,
        expression: crate::BoundExpressionId,
        identity: StorageIdentityId,
    ) -> Result<(), StoragePlanBuildError> {
        if expression.unit() != self.unit {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        let source = self.identity(identity).ok_or(StoragePlanBuildError::MissingIdentity)?;

        if !matches!(source,
            StorageIdentity::Evaluated(owner) | StorageIdentity::Temporary(owner)
                | StorageIdentity::Result(crate::AnyBoundNodeId::Expression(owner)) if *owner == expression)
        {
            return Err(StoragePlanBuildError::BindingIdentityMismatch);
        }

        match self.value_slots.entry(expression) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(identity);
            }
            std::collections::btree_map::Entry::Occupied(slot) if *slot.get() == identity => {}
            std::collections::btree_map::Entry::Occupied(_) => return Err(StoragePlanBuildError::DuplicateBinding),
        }

        Ok(())
    }

    /// Returns the already planned materialized value slot.
    pub fn value_slot(&self, expression: crate::BoundExpressionId) -> Option<StorageIdentityId> {
        self.value_slots.get(&expression).copied()
    }

    /// Records the evaluated handle consumed after its destination is captured.
    /// This never introduces another physical move or borrow of its source.
    pub fn consume_value(
        &mut self,
        occurrence: crate::BoundExecutionSite,
        phase: crate::StorageValueConsumptionPhase,
        path: crate::StoragePath,
    ) -> Result<(), StoragePlanBuildError> {
        if occurrence.node().unit() != self.unit || !path.is_valid_for(self.unit) {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        let identity = self.identity(path.root).ok_or(StoragePlanBuildError::MissingIdentity)?;

        let produced = match identity {
            StorageIdentity::Evaluated(expression)
            | StorageIdentity::Temporary(expression)
            | StorageIdentity::Result(crate::AnyBoundNodeId::Expression(expression)) => {
                self.value_slots.get(expression) == Some(&path.root)
            }
            StorageIdentity::InvocationInput { .. }
            | StorageIdentity::InvocationResult(_)
            | StorageIdentity::ScopedCapability { .. } => true,
            _ => false,
        };

        if !produced {
            return Err(StoragePlanBuildError::BindingIdentityMismatch);
        }

        self.value_consumptions.entry((occurrence, phase)).or_default().insert(path);

        Ok(())
    }

    /// Records the checked type stored by one persistent storage origin.
    pub fn set_identity_type(&mut self, identity: StorageIdentityId, ty: TypeId) -> Result<(), StoragePlanBuildError> {
        if self.identity(identity).is_none() {
            return Err(StoragePlanBuildError::MissingIdentity);
        }

        self.identity_types.insert(identity, ty);

        Ok(())
    }

    /// Records a selected policy borrow, rejecting contradictory selections for the same type.
    pub fn set_owned_borrow(
        &mut self,
        owner: TypeId,
        kind: BorrowKind,
        call: crate::StorageProtocolCall,
    ) -> Result<(), StoragePlanBuildError> {
        match self.owned_borrows.entry((owner, kind)) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(call);
            }
            std::collections::btree_map::Entry::Occupied(entry) if *entry.get() == call => {}
            std::collections::btree_map::Entry::Occupied(_) => {
                return Err(StoragePlanBuildError::BindingIdentityMismatch);
            }
        }

        Ok(())
    }

    /// Records the built-in declaration, and its callable type, whose contract an access of a raw place of `pointee` meets.
    pub fn set_raw_place(
        &mut self,
        pointee: TypeId,
        access: crate::RawPlaceAccess,
        contract: (bray_symbols::CallableInstanceData, TypeId),
    ) {
        let previous = self.raw_places.insert((pointee, access), contract);

        assert!(
            previous.is_none_or(|previous| previous == contract),
            "a raw place access has one contract per pointee, pointee: {pointee:?}, access: {access:?}"
        );
    }

    /// Adds one planned borrow or reborrow capability.
    pub fn push_borrow_capability(
        &mut self,
        capability: PlannedBorrowCapability,
    ) -> Result<BorrowCapabilityId, StoragePlanBuildError> {
        if capability
            .occurrence()
            .is_some_and(|occurrence| occurrence.node().unit() != self.unit)
            || capability.access().unit() != self.unit
            || capability.parent().is_some_and(|parent| parent.unit() != self.unit)
        {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        if self.access(capability.access()).is_none() {
            return Err(StoragePlanBuildError::MissingAccess);
        }

        if capability
            .parent()
            .is_some_and(|parent| self.borrow_capability(parent).is_none())
        {
            return Err(StoragePlanBuildError::MissingBorrowCapability);
        }

        let slot = next_slot(self.borrow_capabilities.len())?;
        let id = BorrowCapabilityId::from_storage_slot(self.unit, slot);

        self.borrow_capabilities.push(capability);

        Ok(id)
    }

    /// Adds one evaluated storage-access occurrence.
    pub fn push_access(&mut self, access: StorageAccess) -> Result<StorageAccessId, StoragePlanBuildError> {
        if !access.is_valid_for(self.unit) {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        self.validate_access_root(access.root())?;

        let slot = next_slot(self.accesses.len())?;
        let id = StorageAccessId::from_storage_slot(self.unit, slot);

        self.accesses.push(access);

        Ok(id)
    }

    /// Adds one branch-dependent alias after all source accesses are established.
    pub fn push_alternative(
        &mut self,
        pattern: crate::BoundPatternId,
        accesses: impl IntoIterator<Item = StorageAccessId>,
    ) -> Result<StorageAlternativeId, StoragePlanBuildError> {
        if pattern.unit() != self.unit {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        let accesses = accesses.into_iter().collect::<Vec<_>>();

        if accesses.is_empty() || accesses.iter().any(|access| self.access(*access).is_none()) {
            return Err(StoragePlanBuildError::MissingAccess);
        }

        let slot = next_slot(self.alternatives.len())?;
        let id = StorageAlternativeId::from_storage_slot(self.unit, slot);

        self.alternatives.push(StorageAlternative::new(pattern, accesses));

        Ok(id)
    }

    /// Associates a semantic identity with persistent storage or a projected access.
    pub fn bind(&mut self, target: StorageBindingTarget, binding: StorageBinding) -> Result<(), StoragePlanBuildError> {
        if let StorageBindingTarget::PatternSubject(pattern) = target
            && pattern.unit() != self.unit
        {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        self.validate_binding(binding)?;

        if !self.binding_matches_identity(target, binding) {
            return Err(StoragePlanBuildError::BindingIdentityMismatch);
        }

        if let Some(existing) = self.bindings.get(&target) {
            return if *existing == binding {
                Ok(())
            } else {
                Err(StoragePlanBuildError::DuplicateBinding)
            };
        }

        self.bindings.insert(target, binding);

        Ok(())
    }

    /// Records an access at its execution node, retaining its source expression.
    pub fn plan_access(
        &mut self,
        node: crate::AnyBoundNodeId,
        expression: crate::BoundExpressionId,
        purpose: StorageAccessPurpose,
        access: StorageAccessId,
    ) -> Result<(), StoragePlanBuildError> {
        self.plan_occurrence_access(node.into(), expression, purpose, access)
    }

    /// Records an access at its exact source or implicit protocol invocation occurrence.
    pub fn plan_occurrence_access(
        &mut self,
        occurrence: crate::BoundExecutionSite,
        expression: crate::BoundExpressionId,
        purpose: StorageAccessPurpose,
        access: StorageAccessId,
    ) -> Result<(), StoragePlanBuildError> {
        if occurrence.node().unit() != self.unit || expression.unit() != self.unit || access.unit() != self.unit {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        if self.access(access).is_none() {
            return Err(StoragePlanBuildError::MissingAccess);
        }

        if !self.planned_accesses.insert((occurrence, expression, purpose, access)) {
            return Ok(());
        }

        self.plans.push(StorageAccessPlan::new(occurrence, expression, purpose, access));

        Ok(())
    }

    /// Returns the storage or access already associated with a semantic identity.
    pub fn binding(&self, target: StorageBindingTarget) -> Option<StorageBinding> {
        self.bindings.get(&target).copied()
    }

    /// Returns a previously established access.
    pub fn access(&self, id: StorageAccessId) -> Option<&StorageAccess> {
        checked_entry(self.unit, id.unit(), id.storage_index(), &self.accesses)
    }

    /// Returns a previously established storage identity.
    pub fn identity(&self, id: StorageIdentityId) -> Option<&StorageIdentity> {
        checked_entry(self.unit, id.unit(), id.storage_index(), &self.identities)
    }

    /// Returns a previously established borrow capability.
    pub fn borrow_capability(&self, id: BorrowCapabilityId) -> Option<&PlannedBorrowCapability> {
        checked_entry(self.unit, id.unit(), id.storage_index(), &self.borrow_capabilities)
    }

    /// Completes the immutable storage plan.
    pub fn finish(self) -> StoragePlan {
        StoragePlan::new(self)
    }

    fn validate_access_root(&self, root: crate::StorageAccessRoot) -> Result<(), StoragePlanBuildError> {
        match root {
            crate::StorageAccessRoot::Storage(storage)
            | crate::StorageAccessRoot::Recovery(storage)
            | crate::StorageAccessRoot::OwnedIndirection { storage, .. } => {
                if self.identity(storage).is_none() {
                    return Err(StoragePlanBuildError::MissingIdentity);
                }
            }
            crate::StorageAccessRoot::Borrow(capability) => {
                if self.borrow_capability(capability).is_none() {
                    return Err(StoragePlanBuildError::MissingBorrowCapability);
                }
            }
            crate::StorageAccessRoot::BorrowedStorage { capability, storage } => {
                if self.borrow_capability(capability).is_none() {
                    return Err(StoragePlanBuildError::MissingBorrowCapability);
                }

                if self.identity(storage).is_none() {
                    return Err(StoragePlanBuildError::MissingIdentity);
                }
            }
        }

        Ok(())
    }

    fn validate_binding(&self, binding: StorageBinding) -> Result<(), StoragePlanBuildError> {
        if binding.unit() != self.unit {
            return Err(StoragePlanBuildError::ForeignUnit);
        }

        match binding {
            StorageBinding::Identity(storage) if self.identity(storage).is_none() => {
                Err(StoragePlanBuildError::MissingIdentity)
            }
            StorageBinding::Access(access) if self.access(access).is_none() => {
                Err(StoragePlanBuildError::MissingAccess)
            }
            StorageBinding::Identity(_) | StorageBinding::Access(_) => Ok(()),
        }
    }

    fn binding_matches_identity(&self, target: StorageBindingTarget, binding: StorageBinding) -> bool {
        let StorageBinding::Identity(storage) = binding else {
            return matches!(
                target,
                StorageBindingTarget::Parameter(_)
                    | StorageBindingTarget::Receiver(_)
                    | StorageBindingTarget::AnonymousParameter(_)
                    | StorageBindingTarget::PredicateParameter(_)
                    | StorageBindingTarget::Entry(_)
                    | StorageBindingTarget::Local(_)
                    | StorageBindingTarget::PatternDiscard(_)
                    | StorageBindingTarget::PatternSubject(_)
                    | StorageBindingTarget::ScopedResultPayload(_)
            );
        };

        match (target, self.identity(storage).cloned()) {
            (StorageBindingTarget::InvocationResult(expected), Some(StorageIdentity::InvocationResult(actual))) => {
                expected == actual
            }
            (
                StorageBindingTarget::InvocationResult(crate::BoundExecutionSite::Node(
                    crate::AnyBoundNodeId::Expression(expected),
                )),
                Some(StorageIdentity::CustomIndexBorrow(actual)),
            ) => expected == actual,
            (
                StorageBindingTarget::InvocationResult(crate::BoundExecutionSite::ScopedEnter(expected)),
                Some(StorageIdentity::ScopedCapability { expression, .. }),
            ) => expected == expression,
            (
                StorageBindingTarget::ScopedResultReplacement(expected),
                Some(StorageIdentity::ScopedResultReplacement(actual)),
            ) => expected == actual,
            (
                StorageBindingTarget::InvocationInput { expression, ordinal },
                Some(StorageIdentity::InvocationInput { expression: actual, ordinal: actual_ordinal }),
            ) => expression == actual && ordinal == actual_ordinal,
            (StorageBindingTarget::Parameter(expected), Some(StorageIdentity::Parameter(actual))) => expected == actual,
            (StorageBindingTarget::Receiver(expected), Some(StorageIdentity::Receiver(actual))) => expected == actual,
            (StorageBindingTarget::AnonymousParameter(expected), Some(StorageIdentity::AnonymousParameter(actual))) => {
                expected == actual
            }
            (StorageBindingTarget::PredicateParameter(expected), Some(StorageIdentity::PredicateParameter(actual))) => {
                expected == actual
            }
            (StorageBindingTarget::PatternDiscard(expected), Some(StorageIdentity::LocalOwned(actual))) => {
                actual == expected.into()
            }
            (StorageBindingTarget::Local(expected), Some(StorageIdentity::ContractParameter(actual))) => {
                expected == actual
            }
            (
                StorageBindingTarget::Local(_),
                Some(StorageIdentity::LocalOwned(_) | StorageIdentity::Alternative { .. } | StorageIdentity::Error(_)),
            )
            | (StorageBindingTarget::Result, Some(StorageIdentity::Result(_))) => true,
            (
                StorageBindingTarget::PostconditionResult(expected),
                Some(StorageIdentity::PostconditionResult(actual)),
            ) => expected == actual,
            (StorageBindingTarget::Entry(expected), Some(StorageIdentity::Entry(actual))) => expected == actual,
            _ => false,
        }
    }
}

fn checked_entry<T>(
    expected_unit: BoundUnitId,
    actual_unit: BoundUnitId,
    index: Option<usize>,
    entries: &[T],
) -> Option<&T> {
    if actual_unit != expected_unit {
        return None;
    }

    index.and_then(|index| entries.get(index))
}

fn next_slot(length: usize) -> Result<u32, StoragePlanBuildError> {
    u32::try_from(length).map_err(|_| StoragePlanBuildError::CapacityExceeded)
}

#[cfg(test)]
mod tests {
    use bray_symbols::{CallableParameterSymbolId, SymbolId};

    use super::{StoragePlanBuildError, StoragePlanBuilder};
    use crate::{BoundUnitId, BoundUnitKind, StorageBinding, StorageBindingTarget, StorageIdentity};

    #[test]
    fn owned_borrow_selections_are_stable_and_distinguish_borrow_kinds() {
        use crate::StorageProtocolCall;

        use bray_symbols::{
            BorrowKind, CallableDefinitionId, CallableInstanceData, FunctionSymbolId, GenericOwnerId,
            GenericSubstitutionData, SemanticValueStore, TypeData,
        };

        let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let ty = values.intern_type(TypeData::tuple([])).expect("fixture type must be interned");

        let other = values
            .intern_type(TypeData::Nullable(ty))
            .expect("fixture type must be interned");

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(1));

        let substitution = values
            .intern_generic_substitution(
                GenericSubstitutionData::try_new(
                    GenericOwnerId::try_new(function.into()).expect("fixture generic owner id must be valid"),
                    [],
                    [],
                )
                .expect("fixture generic substitution data must be valid"),
            )
            .expect("fixture generic substitution must be interned");

        let callable = CallableInstanceData::new(
            CallableDefinitionId::try_new(function.into()).expect("fixture callable definition id must be valid"),
            substitution,
        );

        let shared = StorageProtocolCall::new(callable, ty, ty, ty);
        let mutable = StorageProtocolCall::new(callable, ty, ty, other);
        let mut builder = StoragePlanBuilder::new(BoundUnitId::new(4), BoundUnitKind::CallableBody);

        assert_eq!(builder.set_owned_borrow(ty, BorrowKind::Shared, shared), Ok(()));

        assert_eq!(builder.set_owned_borrow(ty, BorrowKind::Shared, shared), Ok(()));

        assert_eq!(builder.set_owned_borrow(ty, BorrowKind::Mutable, mutable), Ok(()));

        assert_eq!(
            builder.set_owned_borrow(ty, BorrowKind::Shared, mutable),
            Err(StoragePlanBuildError::BindingIdentityMismatch)
        );

        let plan = builder.finish();

        assert_eq!(plan.owned_borrow(ty, BorrowKind::Shared), Some(shared));
        assert_eq!(plan.owned_borrow(ty, BorrowKind::Mutable), Some(mutable));
        assert_eq!(plan.owned_borrow(other, BorrowKind::Shared), None);
        assert_eq!(plan.owned_borrows().count(), 2);
    }

    #[test]
    fn builders_reject_incompatible_identity_relationships() {
        let unit = BoundUnitId::new(4);
        let parameter = CallableParameterSymbolId::from_symbol_id(SymbolId::new(2));
        let mut builder = StoragePlanBuilder::new(unit, BoundUnitKind::CallableBody);

        let storage = match builder.push_identity(StorageIdentity::Parameter(parameter)) {
            Ok(storage) => storage,
            Err(error) => panic!("test parameter storage must build: {error:?}"),
        };

        assert_eq!(
            builder.bind(StorageBindingTarget::Result, StorageBinding::Identity(storage),),
            Err(StoragePlanBuildError::BindingIdentityMismatch)
        );
    }
}
