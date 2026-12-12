use bray_bound_tree::{BoundCallResult, StorageProtocolCall};
use bray_ir::{
    MirBlockId, MirCallableReference, MirOperand, MirOperationKind, MirPlace, MirProjection, MirProjectionKind,
    MirSourceAnchor, MirStoreKind,
};
use bray_symbols::{BorrowKind, CallableAbi, TypeData, TypeId};

use super::LoweringError;
use super::lowerer::Lowerer;

impl Lowerer<'_> {
    /// Returns the place a place names through the pointers lowering made, with each owned target as an `OwnedTarget`
    /// projection.
    pub(super) fn ownership_place(&self, place: &MirPlace) -> MirPlace {
        let addressed = place
            .projections()
            .first()
            .filter(|projection| projection.kind() == &MirProjectionKind::Dereference)
            .and_then(|_| self.builder.addressed_place(place.storage()));

        let Some(addressed) = addressed else {
            return Self::retained_place(place);
        };

        MirPlace::new(
            addressed.storage(),
            addressed
                .projections()
                .iter()
                .cloned()
                .chain(place.projections().iter().skip(1).cloned()),
            place.ty(),
        )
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
        let value = self.push_storage_protocol_call(block, source, owner, call, false)?;

        let logical = self.ownership_place(owner);

        let addressed = MirPlace::new(
            logical.storage(),
            logical.projections().iter().cloned().chain([MirProjection::new(
                MirProjectionKind::OwnedTarget,
                owner.ty(),
                target,
            )]),
            target,
        );

        let storage = self
            .builder
            .push_address_storage(Self::retained_source(source), call.result(), addressed)?;

        let pointer = MirPlace::new(storage, [], call.result());

        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: pointer,
                value,
            },
            None,
        )?;

        Ok(MirPlace::new(
            storage,
            [MirProjection::new(
                MirProjectionKind::Dereference,
                call.result(),
                target,
            )],
            target,
        ))
    }

    pub(super) fn push_storage_protocol_call(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        owner: &MirPlace,
        call: StorageProtocolCall,
        cleanup: bool,
    ) -> Result<MirOperand, LoweringError> {
        let data = self.input.semantic_values().type_data(owner.ty());

        let TypeData::OwnedIndirection { storage, .. } = data else {
            panic!(
                "lowering contract violation: owned place type {:?} must have an owned-indirection representation",
                owner.ty()
            );
        };

        let policy = MirPlace::new(
            owner.storage(),
            owner.projections().iter().cloned().chain([MirProjection::new(
                MirProjectionKind::OwnedStorage,
                owner.ty(),
                *storage,
            )]),
            *storage,
        );

        let parameter = self.input.semantic_values().type_data(call.parameter());

        let borrow = match parameter {
            TypeData::Borrow { kind, .. } => Some(*kind),
            _ => None,
        };

        let signature = self.input.semantic_values().type_data(call.callable_type());

        let TypeData::Callable(signature) = signature else {
            panic!("checked storage protocol retains its callable signature");
        };

        let value = crate::lifecycle_call::lower_lifecycle_call(
            MirCallableReference::new(call.callable(), CallableAbi::Bray),
            call.dispatch(),
            call.parameter(),
            policy,
            borrow,
            BoundCallResult::Immediate(call.result()),
            cleanup,
            None,
            std::sync::Arc::new(
                signature
                    .phase_behaviors()
                    .clone()
                    .with_signature_cancellation(CallableAbi::Bray),
            ),
            |operation, result| {
                self.builder
                    .push_operation(block, Self::retained_source(source), operation, result)
            },
        )?;

        Ok(MirOperand::Value(value))
    }
}
