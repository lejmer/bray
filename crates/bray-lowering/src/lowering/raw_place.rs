use std::sync::Arc;

use bray_bound_tree::{
    CheckedMemoryOperationKind, MemoryAddressKind, MemoryOffsetUnit, MemoryReadKind, RawPlaceAccess, StorageAccessId,
    StorageAccessPlan, StorageAccessPurpose, StorageProjection,
};
use bray_ir::{
    MirBlockId, MirMemoryOperation, MirOperand, MirOperationContract, MirOperationKind, MirPlace, MirProjectionKind,
    MirSourceAnchor, MirStorageKind, MirStoreKind,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::LoweringError;
use super::lowerer::Lowerer;

/// The bounds of a range of raw places, as in `p[a..b]`.
pub(super) struct RawRange {
    pub(super) start: MirOperand,
    pub(super) end: MirOperand,
    /// The type of the indexes.
    pub(super) index: TypeId,
    /// The slice type of the range.
    pub(super) slice: TypeId,
}

impl Lowerer<'_> {
    /// Reaches the raw place that a projection of the raw data pointer at `pointer` names: its target, an element or a
    /// range of elements. Returns `None` when evaluating an index ends the block.
    pub(super) fn lower_raw_projection(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        projection: StorageProjection,
        pointer: MirPlace,
        id: StorageAccessId,
        result_type: TypeId,
    ) -> Result<Option<(MirBlockId, MirPlace)>, LoweringError> {
        let (pointer, pointee, range) = match projection {
            StorageProjection::AddressTarget => (pointer, result_type, None),
            StorageProjection::AddressElement(selector) => {
                let Some((continuation, index)) = self.lower_selector(selector, block)? else {
                    return Ok(None);
                };

                block = continuation;

                (
                    self.element_pointer(block, source, pointer, index, result_type)?,
                    result_type,
                    None,
                )
            }
            StorageProjection::AddressRange { start, end } => {
                let Some((continuation, start)) = self.lower_selector(start, block)? else {
                    return Ok(None);
                };

                let Some((continuation, end)) = self.lower_selector(end, continuation)? else {
                    return Ok(None);
                };

                block = continuation;

                let TypeData::Slice(element) = self.input.semantic_values().type_data(result_type) else {
                    panic!("a range of raw places is a slice, found {result_type:?}");
                };

                let element = *element;
                let index = self.builder.operand_type(&start);
                let pointer = self.element_pointer(block, source, pointer, start.clone(), element)?;
                let range = RawRange { start, end, index, slice: result_type };

                (pointer, element, Some(range))
            }
            _ => panic!("only a raw data pointer projects to a raw place, found {projection:?}"),
        };

        Ok(Some((
            block,
            self.project_raw_place(block, source, pointer, id, pointee, range)?,
        )))
    }

    /// Returns a temporary that holds the pointer `index` elements of `pointee` after the one in `pointer`.
    fn element_pointer(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        pointer: MirPlace,
        index: MirOperand,
        pointee: TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let pointer_type = pointer.ty();
        let index_type = self.builder.operand_type(&index);

        let offset = MirMemoryOperation::new(
            CheckedMemoryOperationKind::Offset { unit: MemoryOffsetUnit::Element, pointee },
            vec![MirOperand::Copy(pointer), index],
            vec![pointer_type, index_type],
            Some(pointer_type),
        );

        self.temporary_of(block, source, MirOperationKind::Memory(Box::new(offset)), pointer_type)
    }

    /// Stores the result of an operation in a new temporary and returns its place.
    fn temporary_of(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        operation: MirOperationKind,
        ty: TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let value = self
            .builder
            .push_operation(block, source.clone(), operation, Some(ty))?
            .result()
            .expect("an operation with a result type publishes its value");

        let storage = self.builder.push_storage(source.clone(), MirStorageKind::Temporary, ty)?;
        let place = MirPlace::new(storage, [], ty);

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

        Ok(place)
    }

    /// Reaches the raw place at the address in `pointer` and returns its place. Reading it reads the value into a
    /// temporary. Assigning or borrowing it borrows the target through the pointer. Either way the operation keeps the
    /// contract of the built-in declaration for that access, so the body has to meet its trusted requirements.
    ///
    /// With `range`, the place is the slice of elements of `pointee` from the element at `pointer` on, between the
    /// start and end indexes, and the body borrows it.
    pub(super) fn project_raw_place(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        pointer: MirPlace,
        id: StorageAccessId,
        pointee: TypeId,
        range: Option<RawRange>,
    ) -> Result<MirPlace, LoweringError> {
        let access = match (&range, self.raw_place_access(id)) {
            (None, access) => access,
            (Some(_), RawPlaceAccess::Borrow(kind)) => RawPlaceAccess::BorrowRange(kind),
            (Some(_), RawPlaceAccess::Assign | RawPlaceAccess::Update) => {
                RawPlaceAccess::BorrowRange(BorrowKind::Mutable)
            }
            (Some(_), _) => RawPlaceAccess::BorrowRange(BorrowKind::Shared),
        };

        let target = range.as_ref().map_or(pointee, |range| range.slice);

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
            RawPlaceAccess::Assign
            | RawPlaceAccess::Update
            | RawPlaceAccess::Borrow(_)
            | RawPlaceAccess::BorrowRange(_) => {
                let kind = match access {
                    RawPlaceAccess::Borrow(kind) | RawPlaceAccess::BorrowRange(kind) => kind,
                    _ => BorrowKind::Mutable,
                };

                let values = self.input.semantic_values();

                let owner_type =
                    values.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: pointer_type })?;

                let result = values.intern_type(TypeData::Borrow { kind, target })?;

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

                let mut operands = vec![MirOperand::Value(owner), MirOperand::Copy(pointer)];
                let mut operand_types = vec![owner_type, pointer_type];

                let kind = match range {
                    Some(range) => {
                        operands.extend([range.start, range.end]);
                        operand_types.extend([range.index, range.index]);

                        CheckedMemoryOperationKind::BorrowRangeFrom { kind, element: pointee }
                    }
                    None => CheckedMemoryOperationKind::BorrowFrom { kind, pointee },
                };

                (kind, operands, operand_types, result)
            }
        };

        let memory = MirMemoryOperation::new(kind, operands, operand_types, Some(result)).with_contract(contract);

        let place = self.temporary_of(block, source, MirOperationKind::Memory(Box::new(memory)), result)?;

        Ok(match access {
            RawPlaceAccess::Read => place,
            RawPlaceAccess::Assign
            | RawPlaceAccess::Update
            | RawPlaceAccess::Borrow(_)
            | RawPlaceAccess::BorrowRange(_) => place.project(MirProjectionKind::Dereference, target),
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
                RawPlaceAccess::BorrowRange(_) => unreachable!("a single raw place has no range"),
            })
            .unwrap_or(RawPlaceAccess::Read);

        if access == RawPlaceAccess::Assign && observed {
            RawPlaceAccess::Update
        } else {
            access
        }
    }
}
