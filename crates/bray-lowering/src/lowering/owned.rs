use bray_bound_tree::{BoundCallResult, StorageProtocolCall};
use bray_ir::{
    MirBlockId, MirCallableReference, MirCapacityError, MirOperand, MirOperationKind, MirPlace, MirProjectionKind,
    MirSourceAnchor, MirStorageKind, MirStoreKind, MirUnitBuilder, named_place,
};
use bray_symbols::{BorrowKind, CallableAbi, SemanticValueStore, TypeData, TypeId};

use super::LoweringError;
use super::lowerer::Lowerer;

impl Lowerer<'_> {
    /// Returns the place a place names through the pointers lowering made, with each owned target as an `OwnedTarget`
    /// projection.
    pub(super) fn ownership_place(&self, place: &MirPlace) -> MirPlace {
        let (storage, projections) = named_place(
            |storage| self.builder.addressed_place(storage),
            place.storage(),
            place.projections(),
        );

        MirPlace::new(storage, projections.iter().cloned(), place.ty())
    }

    pub(super) fn owned_target_call(&self, owner: TypeId, kind: BorrowKind) -> Option<StorageProtocolCall> {
        self.input.storage_plan().owned_borrow(owner, kind)
    }

    pub(super) fn project_owned_target(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        owner: &MirPlace,
        call: StorageProtocolCall,
        target: TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let addressed = self.ownership_place(owner).project(MirProjectionKind::OwnedTarget, target);

        let place = reach_owned_target(
            &mut self.builder,
            self.input.semantic_values(),
            block,
            source,
            owner,
            call,
            Some(addressed),
        )?;

        Ok(place)
    }
}

/// Reaches the target of the owned indirection in `owner` through the storage policy's borrow, and returns its place.
/// `addressed` is the target's place in terms of its owner, for a body whose check follows ownership through the pointer.
pub(crate) fn reach_owned_target(
    builder: &mut MirUnitBuilder,
    values: &SemanticValueStore,
    block: MirBlockId,
    source: &MirSourceAnchor,
    owner: &MirPlace,
    call: StorageProtocolCall,
    addressed: Option<MirPlace>,
) -> Result<MirPlace, MirCapacityError> {
    let TypeData::OwnedIndirection { storage, target } = values.type_data(owner.ty()) else {
        panic!(
            "lowering contract violation: owned place type {:?} must have an owned-indirection representation",
            owner.ty()
        );
    };

    let TypeData::Borrow { kind, .. } = values.type_data(call.parameter()) else {
        panic!("a storage policy reaches its target through a borrow: {call:?}");
    };

    let TypeData::Callable(signature) = values.type_data(call.callable_type()) else {
        panic!("checked storage protocol retains its callable signature");
    };

    let value = if values.is_owned_view(owner.ty()) {
        let borrow = MirOperationKind::Borrow {
            kind: *kind,
            place: owner.project(MirProjectionKind::OwnedTarget, *target),
        };

        builder
            .push_operation(block, source.clone(), borrow, Some(call.result()))?
            .result()
            .expect("a borrow produces its borrow value")
    } else {
        crate::lifecycle_call::lower_lifecycle_call(
            MirCallableReference::new(call.callable(), CallableAbi::Bray),
            call.dispatch(),
            call.parameter(),
            owner.project(MirProjectionKind::OwnedStorage, *storage),
            Some(*kind),
            BoundCallResult::Immediate(call.result()),
            false,
            None,
            std::sync::Arc::new(signature.phase_behaviors().clone()),
            |operation, result| builder.push_operation(block, source.clone(), operation, result),
        )?
    };

    let pointer = match addressed {
        Some(addressed) => builder.push_address_storage(source.clone(), call.result(), addressed)?,
        None => builder.push_storage(source.clone(), MirStorageKind::Temporary, call.result())?,
    };

    let pointer = MirPlace::new(pointer, [], call.result());

    builder.push_operation(
        block,
        source.clone(),
        MirOperationKind::Store {
            kind: MirStoreKind::Initialize,
            destination: pointer.clone(),
            value: MirOperand::Value(value),
        },
        None,
    )?;

    Ok(pointer.project(MirProjectionKind::Dereference, *target))
}
