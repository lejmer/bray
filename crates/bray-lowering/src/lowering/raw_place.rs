use std::sync::Arc;

use bray_bound_tree::{
    CheckedMemoryOperationKind, MemoryAddressKind, MemoryReadKind, RawPlaceAccess, StorageAccessId, StorageAccessPlan,
    StorageAccessPurpose,
};
use bray_ir::{
    MirBlockId, MirMemoryOperation, MirOperand, MirOperationContract, MirOperationKind, MirPlace, MirProjectionKind,
    MirSourceAnchor, MirStorageKind, MirStoreKind,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::LoweringError;
use super::lowerer::Lowerer;

impl Lowerer<'_> {
    /// Reaches the raw place at the address in `pointer` and returns its place. Reading it reads the value into a
    /// temporary. Assigning or borrowing it borrows the target through the pointer. Either way the operation keeps the
    /// contract of the built-in declaration for that access, so the body has to meet its trusted requirements.
    pub(super) fn project_raw_place(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        pointer: MirPlace,
        id: StorageAccessId,
        pointee: TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let access = self.raw_place_access(id);

        let (callable, callable_type) = self.input.storage_plan().raw_place(pointee, access).unwrap_or_else(|| {
            panic!("storage planning selects the contract of each raw place access, pointee: {pointee:?}, {access:?}")
        });

        let TypeData::Callable(signature) = self.input.semantic_values().type_data(callable_type) else {
            panic!("a raw place contract keeps its callable signature, access: {access:?}");
        };

        let contract = MirOperationContract::new(
            callable,
            Arc::new(signature.phase_behaviors().clone()),
            signature.parameters().len(),
        );

        let pointer_type = pointer.ty();

        let (kind, operands, operand_types, result) = match access {
            RawPlaceAccess::Read => {
                let plan = self.input.storage_plan();

                let moves = plan.access_plans().iter().any(|access| {
                    access.access() == id && plan.effective_purpose(*access) == StorageAccessPurpose::Move
                });

                let kind = if moves {
                    MemoryReadKind::Move
                } else {
                    MemoryReadKind::Copy
                };

                (
                    CheckedMemoryOperationKind::Read { pointee, kind },
                    vec![MirOperand::Copy(pointer)],
                    vec![pointer_type],
                    pointee,
                )
            }
            RawPlaceAccess::Assign | RawPlaceAccess::Update | RawPlaceAccess::Borrow(_) => {
                let kind = if access == RawPlaceAccess::Borrow(BorrowKind::Shared) {
                    BorrowKind::Shared
                } else {
                    BorrowKind::Mutable
                };

                let values = self.input.semantic_values();

                let owner_type =
                    values.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: pointer_type })?;

                let result = values.intern_type(TypeData::Borrow { kind, target: pointee })?;

                let owner = self
                    .builder
                    .push_operation(
                        block,
                        source.clone(),
                        MirOperationKind::Borrow { kind: BorrowKind::Shared, place: pointer.clone() },
                        Some(owner_type),
                    )?
                    .result()
                    .expect("a borrow publishes its value");

                let kind = match kind {
                    BorrowKind::Shared => MemoryAddressKind::Shared,
                    BorrowKind::Mutable => MemoryAddressKind::Mutable,
                };

                (
                    CheckedMemoryOperationKind::BorrowFrom { kind, pointee },
                    vec![MirOperand::Value(owner), MirOperand::Copy(pointer)],
                    vec![owner_type, pointer_type],
                    result,
                )
            }
        };

        let memory = MirMemoryOperation::new(kind, operands, operand_types, Some(result)).with_contract(contract);

        let value = self
            .builder
            .push_operation(block, source.clone(), MirOperationKind::Memory(Box::new(memory)), Some(result))?
            .result()
            .expect("a raw place access publishes its value");

        let storage = self.builder.push_storage(source.clone(), MirStorageKind::Temporary, result)?;
        let place = MirPlace::new(storage, [], result);

        self.builder.push_operation(
            block,
            source.clone(),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: place.clone(),
                value: MirOperand::Value(value),
            },
            None,
        )?;

        Ok(match access {
            RawPlaceAccess::Read => place,
            RawPlaceAccess::Assign | RawPlaceAccess::Update | RawPlaceAccess::Borrow(_) => {
                place.project(MirProjectionKind::Dereference, pointee)
            }
        })
    }

    /// Returns how the body uses the raw place that an access reaches. A borrow of the place, as in `&p.*`, plans its
    /// own access through the borrow, which names the place's access. A use that changes the place decides over one that
    /// only reads it, and an assignment that also reads the place, as `p.* += 1` does, needs what both need.
    fn raw_place_access(&self, id: StorageAccessId) -> RawPlaceAccess {
        let plan = self.input.storage_plan();

        let uses = |access: &StorageAccessPlan| {
            access.access() == id
                || plan
                    .borrow_for_plan(*access)
                    .and_then(|borrow| plan.borrow_capability(borrow))
                    .is_some_and(|borrow| borrow.access() == id)
        };

        let purposes = plan
            .access_plans()
            .iter()
            .filter(|access| uses(access))
            .map(|access| plan.effective_purpose(*access))
            .collect::<Vec<_>>();

        let observed = purposes
            .iter()
            .any(|purpose| purpose.transfers_value() || *purpose == StorageAccessPurpose::Read);

        let access = purposes
            .into_iter()
            .map(|purpose| match purpose {
                StorageAccessPurpose::Borrow(kind) => RawPlaceAccess::Borrow(kind),
                StorageAccessPurpose::Assignment | StorageAccessPurpose::Write | StorageAccessPurpose::Initialize => {
                    RawPlaceAccess::Assign
                }
                _ => RawPlaceAccess::Read,
            })
            .max_by_key(|access| match access {
                RawPlaceAccess::Read => 0,
                RawPlaceAccess::Borrow(BorrowKind::Shared) => 1,
                RawPlaceAccess::Assign | RawPlaceAccess::Update => 2,
                RawPlaceAccess::Borrow(BorrowKind::Mutable) => 3,
            })
            .unwrap_or(RawPlaceAccess::Read);

        if access == RawPlaceAccess::Assign && observed {
            RawPlaceAccess::Update
        } else {
            access
        }
    }
}
