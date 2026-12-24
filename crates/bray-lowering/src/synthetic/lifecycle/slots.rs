use bray_bound_tree::{
    BoundCallResult, CheckedMemoryOperationKind, LifecycleAction, LifecycleCallable, LifecyclePhase, MemoryAddressKind,
    SlotBufferLifecycle,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirCall, MirCallTarget, MirCallableReference, MirEdge, MirGeneratedLifecycleRole, MirMemoryOperation,
    MirOperand, MirOperationKind, MirPlace, MirProjectionKind, MirSourceAnchor, MirStorageKind, MirStoreKind,
    MirTerminatorKind, MirUnitBuilder,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::super::{SyntheticLowerer, SyntheticLoweringContext, SyntheticLoweringError};
use super::aggregate::StoredElements;

// The members of the recognized declaration in their declared order.
const SLOTS_MEMBER: u32 = 0;
const OCCUPANCY_MEMBER: u32 = 1;

/// The place in a loop over slots that asks the occupancy for the next slot that holds an element.
pub(super) struct SlotSearch {
    /// The block that asks.
    pub(super) block: MirBlockId,
    /// The slot that the loop visited last, or the number of slots before the first one.
    position: MirPlace,
    /// The end of the next slot, or zero when no element is left.
    pub(super) next: MirOperand,
}

impl<C: SyntheticLoweringContext + ?Sized> SyntheticLowerer<'_, C> {
    /// Visits the elements of a slot buffer. A role that ends the buffer then releases the memory and ends the
    /// occupancy, which has to outlive the last element.
    pub(super) fn push_slot_buffer_lifecycle(
        &mut self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        role: MirGeneratedLifecycleRole,
        place: &MirPlace,
        lifecycle: &SlotBufferLifecycle,
    ) -> Result<MirBlockId, C::Error> {
        let slots = place.project(MirProjectionKind::TupleField(SLOTS_MEMBER), lifecycle.buffer);
        let occupancy = place.project(MirProjectionKind::TupleField(OCCUPANCY_MEMBER), lifecycle.occupancy);

        let ends = matches!(
            role,
            MirGeneratedLifecycleRole::Destroy(_) | MirGeneratedLifecycleRole::ReleaseBuffer
        );

        let (sequence, capacity) = self.push_slot_sequence(builder, block, source, &slots, lifecycle.element)?;

        let elements = StoredElements::Marked {
            occupancy: occupancy.clone(),
            next: lifecycle.next.clone(),
            vacate: ends.then(|| lifecycle.vacate.clone()),
        };

        let block = self.push_sequence_lifecycle(
            builder,
            block,
            source,
            role,
            sequence,
            lifecycle.element,
            capacity,
            elements,
        )?;

        if !ends {
            return Ok(block);
        }

        self.push_buffer_release(builder, block, source, &slots, lifecycle.element)?;

        self.push_lifecycle_operation(
            builder,
            block,
            source,
            super::outgoing::discharge(builder.target().runtime_abi(), slots.ty()),
        )?;

        if matches!(
            self.context.lifecycle_action(lifecycle.occupancy, LifecyclePhase::Destroy)?,
            LifecycleAction::None
        ) {
            return Ok(block);
        }

        self.push_child_lifecycle_operations(builder, block, source, role, [Ok(occupancy)])
    }

    /// Borrows all slots of a buffer as a sequence, whether they hold an element or not, and returns it with its length.
    fn push_slot_sequence(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        slots: &MirPlace,
        element: TypeId,
    ) -> Result<(MirPlace, MirOperand), C::Error> {
        let values = self.context.semantic_values();
        let integer = self.context.representation_type(RepresentationRole::ScalarUsize)?;

        let pointer = self
            .context
            .compiler_known_symbols()
            .unary_representation_type(values, RepresentationRole::RawPointer, element)
            .map_err(SyntheticLoweringError::SemanticValue)?
            .expect("a raw pointer represents the address of an element");

        let slice = values
            .intern_type(TypeData::Slice(element))
            .map_err(SyntheticLoweringError::SemanticValue)?;

        let sequence = self.borrow_type(BorrowKind::Mutable, slice)?;
        let buffer_borrow = self.borrow_type(BorrowKind::Mutable, slots.ty())?;
        let pointer_borrow = self.borrow_type(BorrowKind::Shared, pointer)?;

        let buffer = self.push_slot_operand(
            builder,
            block,
            source,
            MirOperationKind::Borrow { kind: BorrowKind::Mutable, place: slots.clone() },
            buffer_borrow,
        )?;

        let observe = |kind, result| {
            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                kind,
                [MirOperand::Copy(buffer.clone())],
                [buffer_borrow],
                Some(result),
            )))
        };

        let first = self.push_slot_operand(
            builder,
            block,
            source,
            observe(CheckedMemoryOperationKind::RawBufferPointer, pointer),
            pointer,
        )?;

        let capacity = self.push_slot_operand(
            builder,
            block,
            source,
            observe(CheckedMemoryOperationKind::RawBufferCapacity, integer),
            integer,
        )?;

        let owner = self.push_slot_operand(
            builder,
            block,
            source,
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place: first.clone() },
            pointer_borrow,
        )?;

        let start =
            crate::operand::integer_constant(values, integer, 0).map_err(SyntheticLoweringError::SemanticValue)?;

        let range = MirMemoryOperation::new(
            CheckedMemoryOperationKind::BorrowRangeFrom { kind: MemoryAddressKind::Mutable, element },
            [
                MirOperand::Copy(owner),
                MirOperand::Copy(first),
                start,
                MirOperand::Copy(capacity.clone()),
            ],
            [pointer_borrow, pointer, integer, integer],
            Some(sequence),
        );

        let all =
            self.push_slot_operand(builder, block, source, MirOperationKind::Memory(Box::new(range)), sequence)?;

        Ok((all.project(MirProjectionKind::Dereference, slice), MirOperand::Copy(capacity)))
    }

    /// Starts the visit of the slots that hold an element after `block`. `capacity` is the number of slots.
    pub(super) fn push_slot_search(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        occupancy: &MirPlace,
        next: &LifecycleCallable,
        capacity: MirOperand,
    ) -> Result<SlotSearch, C::Error> {
        let integer = builder.operand_type(&capacity);

        let position = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, integer)
            .map_err(|cause| self.capacity_error(cause))?;

        let position = MirPlace::new(position, [], integer);

        let search = builder
            .push_block(source.clone(), builder.block_kind(block))
            .map_err(|cause| self.capacity_error(cause))?;

        self.search_from(
            builder,
            block,
            source,
            (search, &position),
            MirStoreKind::Initialize,
            capacity.clone(),
        )?;

        let arguments = [MirOperand::Copy(position.clone()), capacity];
        let call = self.slot_call(builder, search, source, occupancy, BorrowKind::Shared, next, arguments)?;

        let next = self
            .push_slot_operand(builder, search, source, call, next.result.ty())
            .map(MirOperand::Copy)?;

        Ok(SlotSearch { block: search, position, next })
    }

    /// Ends `block`, which visited the slot at `index`, and continues with the slot after it.
    pub(super) fn continue_slot_search(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        search: &SlotSearch,
        index: MirOperand,
    ) -> Result<(), C::Error> {
        self.search_from(
            builder,
            block,
            source,
            (search.block, &search.position),
            MirStoreKind::Assign,
            index,
        )
    }

    fn search_from(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        (search, position): (MirBlockId, &MirPlace),
        kind: MirStoreKind,
        value: MirOperand,
    ) -> Result<(), C::Error> {
        self.push_lifecycle_operation(
            builder,
            block,
            source,
            MirOperationKind::Store { kind, destination: position.clone(), value },
        )?;

        builder.set_terminator(block, source.clone(), MirTerminatorKind::Goto(MirEdge::new(search, [])));

        Ok(())
    }

    /// Returns the operation that records in `block` that the slot at `index` holds no element any more.
    pub(super) fn slot_vacancy(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        occupancy: &MirPlace,
        vacate: &LifecycleCallable,
        index: MirOperand,
    ) -> Result<MirOperationKind, C::Error> {
        self.slot_call(builder, block, source, occupancy, BorrowKind::Mutable, vacate, [index])
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a call of an occupancy joins its borrow mode and arguments with the MIR emission position"
    )]
    fn slot_call(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        occupancy: &MirPlace,
        kind: BorrowKind,
        callable: &LifecycleCallable,
        arguments: impl IntoIterator<Item = MirOperand>,
    ) -> Result<MirOperationKind, C::Error> {
        assert!(
            matches!(callable.result, BoundCallResult::Immediate(_)),
            "the occupancy answers at once: {callable:?}"
        );

        let receiver = self.push_slot_operand(
            builder,
            block,
            source,
            MirOperationKind::Borrow { kind, place: occupancy.clone() },
            callable.receiver,
        )?;

        let call = MirCall::protocol(
            MirCallTarget::Direct(MirCallableReference::new(callable.callable, callable.abi)),
            callable.result,
            std::iter::once(MirOperand::Copy(receiver)).chain(arguments),
            [],
        )
        // Every call of the method shares its checked behavior.
        .with_phase_behaviors(callable.phase_behaviors.clone());

        assert!(
            call.has_non_unwinding_invocation(),
            "a method of an occupancy always returns: {callable:?}"
        );

        Ok(MirOperationKind::Call(Box::new(call)))
    }

    fn borrow_type(&self, kind: BorrowKind, target: TypeId) -> Result<TypeId, C::Error> {
        Ok(self
            .context
            .semantic_values()
            .intern_type(TypeData::Borrow { kind, target })
            .map_err(SyntheticLoweringError::SemanticValue)?)
    }

    /// Keeps the result of an operation in storage, because cleanup that suspends reads it in a later frame state.
    fn push_slot_operand(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        operation: MirOperationKind,
        ty: TypeId,
    ) -> Result<MirPlace, C::Error> {
        let value = builder
            .push_operation(block, source.clone(), operation, Some(ty))
            .map_err(|cause| self.capacity_error(cause))?
            .result()
            .expect("an operation with a result type publishes its value");

        let storage = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, ty)
            .map_err(|cause| self.capacity_error(cause))?;

        let place = MirPlace::new(storage, [], ty);

        self.push_lifecycle_operation(
            builder,
            block,
            source,
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: place.clone(),
                value: MirOperand::Value(value),
            },
        )?;

        Ok(place)
    }
}
