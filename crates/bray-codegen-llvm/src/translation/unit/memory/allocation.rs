use std::sync::Arc;

use bray_codegen::{CodegenFailure, CodegenFieldLayout, CodegenTypeKind};
use bray_ir::{MirHelperReference, MirMemoryOperation, MirOperation, MirOperationId, MirStandardLibraryHelper};
use bray_runtime_abi::NativeRunState;
use inkwell::IntPredicate;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

use super::super::core::UnitTranslator;
use super::super::support::{int_value, llvm, native_run_state_is, next_helper, pointer_value};
use super::support::LoadedMemoryAggregate;

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn translate_raw_buffer_allocation(
        &mut self,
        operation_id: MirOperationId,
        operation: &MirOperation,
        memory: &MirMemoryOperation,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let [capacity, bytes, alignment] = memory.operands() else {
            panic!("checked raw buffer allocation retains its capacity and layout");
        };

        let capacity = self.pointer_sized_memory_operand(capacity)?;
        let bytes = self.pointer_sized_memory_operand(bytes)?;
        let alignment = self.pointer_sized_memory_operand(alignment)?;
        let result = self.operation_result_type(operation);
        let empty_value = self.zeroed_value(result, "memory.buffer.empty")?;

        let empty = self.builder.get_insert_block().expect("allocation has an entry block");

        let allocate = self.types.context().append_basic_block(self.function, "memory.buffer.allocate");

        let done = self
            .types
            .context()
            .append_basic_block(self.function, "memory.buffer.allocated");

        let present = llvm(self.builder.build_int_compare(
            IntPredicate::NE,
            capacity,
            self.pointer_integer_type().const_zero(),
            "memory.buffer.owns_storage",
        ))?;

        // A zero-capacity buffer skips the allocator but still needs a valid
        // checked-call outcome on the continuation shared with the allocating path.
        let outcome = if self.checked_call_operations.contains(&operation_id) {
            let outcome = self.checked_call_panic_report_context()?;

            self.set_pending_call_context(outcome)?;

            Some(outcome)
        } else {
            None
        };

        llvm(self.builder.build_conditional_branch(present, allocate, done))?;

        self.builder.position_at_end(allocate);

        let helpers = self.operation_helpers(operation_id)?;
        let mut helpers = helpers.iter();

        let helper = next_helper(
            &mut helpers,
            &MirHelperReference::StandardLibrary(MirStandardLibraryHelper::MemoryAllocate),
        );

        let arguments = [bytes.into(), alignment.into()];

        let pointer = match outcome {
            Some(outcome) => self.invoke_helper_with_panic_report_context(helper, &arguments, outcome),
            None => self.invoke_helper(helper, &arguments),
        }?
        .and_then(pointer_value)
        .expect("checked allocator produces a pointer on normal completion");

        self.observe_memory_allocation(bytes)?;

        let owner = self.memory_owner(result, pointer)?;

        let value = self.construct_positional_product(
            result,
            &[
                owner,
                capacity.into(),
                self.pointer_integer_type().const_zero().into(),
            ],
        )?;

        let allocated = self
            .builder
            .get_insert_block()
            .expect("checked allocator retains its normal continuation");

        llvm(self.builder.build_unconditional_branch(done))?;
        self.builder.position_at_end(done);

        let value_phi = llvm(self.builder.build_phi(value.get_type(), "memory.buffer.owner"))?;

        value_phi.add_incoming(&[(&empty_value, empty), (&value, allocated)]);

        Ok(value_phi.as_basic_value())
    }

    pub(super) fn translate_raw_memory_allocation(
        &mut self,
        operation_id: MirOperationId,
        operation: &MirOperation,
        memory: &MirMemoryOperation,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let [bytes, alignment] = memory.operands() else {
            panic!("checked MIR memory translation violated an established compiler contract");
        };

        let bytes = self.pointer_sized_memory_operand(bytes)?;
        let alignment = self.pointer_sized_memory_operand(alignment)?;
        let result = self.operation_result_type(operation);

        let BasicTypeEnum::PointerType(_) = self.types.map(result)? else {
            panic!("checked MIR memory translation violated an established compiler contract");
        };

        let helpers = self.operation_helpers(operation_id)?;
        let mut helpers = helpers.iter();

        let helper = next_helper(
            &mut helpers,
            &MirHelperReference::StandardLibrary(MirStandardLibraryHelper::MemoryAllocate),
        );

        let pointer = self
            .invoke_operation_helper(operation_id, helper, &[bytes.into(), alignment.into()])?
            .and_then(pointer_value)
            .expect("checked MIR memory translation requires an established mapping or value");

        self.observe_memory_allocation(bytes)?;

        Ok(pointer.into())
    }

    pub(super) fn translate_raw_memory_deallocation(
        &mut self,
        operation_id: MirOperationId,
        memory: &MirMemoryOperation,
    ) -> Result<(), CodegenFailure> {
        let [pointer, bytes, alignment] = memory.operands() else {
            panic!("checked MIR memory translation violated an established compiler contract");
        };

        let pointer = self.memory_pointer(pointer)?;
        let bytes = self.pointer_sized_memory_operand(bytes)?;
        let alignment = self.pointer_sized_memory_operand(alignment)?;

        self.free_memory(operation_id, pointer, bytes, alignment)
    }

    pub(super) fn translate_owned_memory_allocation(
        &mut self,
        operation_id: MirOperationId,
        operation: &MirOperation,
        memory: &MirMemoryOperation,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let [layout] = memory.operands() else {
            panic!("checked MIR memory translation violated an established compiler contract");
        };

        let [layout_type] = memory.operand_types() else {
            panic!("checked MIR memory translation violated an established compiler contract");
        };

        let (layout, layout_fields) = self.memory_aggregate_operand(layout, *layout_type, 2)?;

        let bytes = self.memory_aggregate_integer(layout, &layout_fields, 0)?;
        let alignment = self.memory_aggregate_integer(layout, &layout_fields, 1)?;
        let result = self.operation_result_type(operation);

        let result_fields = self.aggregate_fields(result);

        if result_fields.len() != 3 {
            panic!("checked MIR memory translation violated an established compiler contract");
        }

        let helpers = self.operation_helpers(operation_id)?;
        let mut helpers = helpers.iter();

        let helper = next_helper(
            &mut helpers,
            &MirHelperReference::StandardLibrary(MirStandardLibraryHelper::MemoryAllocate),
        );

        let pointer = self
            .invoke_operation_helper(operation_id, helper, &[bytes.into(), alignment.into()])?
            .and_then(pointer_value)
            .expect("checked MIR memory translation requires an established mapping or value");

        self.observe_memory_allocation(bytes)?;

        let owner = self.memory_owner(result, pointer)?;

        self.construct_positional_product(result, &[owner, bytes.into(), alignment.into()])
    }

    pub(super) fn translate_owned_memory_deallocation(
        &mut self,
        operation_id: MirOperationId,
        memory: &MirMemoryOperation,
    ) -> Result<(), CodegenFailure> {
        let [allocation] = memory.operands() else {
            panic!("checked MIR memory translation violated an established compiler contract");
        };

        let [allocation_type] = memory.operand_types() else {
            panic!("checked MIR memory translation violated an established compiler contract");
        };

        let (allocation, fields) = self.memory_aggregate_operand(allocation, *allocation_type, 3)?;

        let pointer = self.memory_owner_address(allocation, &fields)?;
        let bytes = self.memory_aggregate_integer(allocation, &fields, 1)?;
        let alignment = self.memory_aggregate_integer(allocation, &fields, 2)?;

        self.free_memory(operation_id, pointer, bytes, alignment)
    }

    /// Frees memory with the standard library.
    pub(in crate::translation::unit) fn free_memory(
        &mut self,
        operation_id: MirOperationId,
        pointer: PointerValue<'context>,
        bytes: IntValue<'context>,
        alignment: IntValue<'context>,
    ) -> Result<(), CodegenFailure> {
        let result = self.call_total_memory_helper(
            operation_id,
            MirStandardLibraryHelper::MemoryDeallocate,
            &[pointer.into(), bytes.into(), alignment.into()],
        )?;

        assert!(result.is_none(), "the function that frees memory returns nothing");

        Ok(())
    }

    /// Gives an allocation more bytes with the standard library, and keeps the first `kept` of them. A null pointer in
    /// place of an allocation asks for a new one. A null result leaves the allocation as it is.
    pub(super) fn reallocate_memory(
        &mut self,
        operation_id: MirOperationId,
        pointer: PointerValue<'context>,
        kept: IntValue<'context>,
        bytes: IntValue<'context>,
        alignment: IntValue<'context>,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        self.call_total_memory_helper(
            operation_id,
            MirStandardLibraryHelper::MemoryReallocate,
            &[pointer.into(), kept.into(), bytes.into(), alignment.into()],
        )
        .map(|result| {
            result
                .and_then(pointer_value)
                .expect("the function that reallocates memory returns a pointer")
        })
    }

    /// Calls a memory function of the standard library that promises `total`, so nothing reads its outcome.
    fn call_total_memory_helper(
        &mut self,
        operation_id: MirOperationId,
        helper: MirStandardLibraryHelper,
        arguments: &[BasicValueEnum<'context>],
    ) -> Result<Option<BasicValueEnum<'context>>, CodegenFailure> {
        let helpers = self.operation_helpers(operation_id)?;
        let helper = next_helper(&mut helpers.iter(), &MirHelperReference::StandardLibrary(helper));
        let outcome = self.checked_call_panic_report_context()?;

        self.invoke_helper_with_panic_report_context(helper, arguments, outcome)
    }

    pub(super) fn memory_aggregate_operand(
        &mut self,
        operand: &bray_ir::MirOperand,
        ty: bray_symbols::TypeId,
        field_count: usize,
    ) -> Result<(BasicValueEnum<'context>, Arc<[CodegenFieldLayout]>), CodegenFailure> {
        let fields = self.aggregate_fields(ty);

        assert_eq!(
            fields.len(),
            field_count,
            "memory aggregate type {ty:?} has the wrong field count"
        );

        let value = self.operand(operand)?;

        Ok((value, fields))
    }

    pub(super) fn memory_aggregate_integer(
        &mut self,
        value: BasicValueEnum<'context>,
        fields: &[CodegenFieldLayout],
        index: usize,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        self.layout_field_value(value, fields, index)
            .map(|value| {
                int_value(value).expect("checked MIR memory translation requires an established mapping or value")
            })
            .and_then(|value| self.pointer_sized_integer(value.into()))
    }

    /// Returns the address that a raw buffer or a raw allocation owns, which its first field holds in an owned pointer.
    pub(super) fn memory_owner_address(
        &mut self,
        value: BasicValueEnum<'context>,
        fields: &[CodegenFieldLayout],
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let owner = self.layout_field_value(value, fields, 0)?;
        let owner_fields = self.aggregate_fields(fields[0].ty());

        self.layout_field_value(owner, &owner_fields, 0).map(|address| {
            pointer_value(address).expect("checked MIR memory translation requires an established mapping or value")
        })
    }

    /// Returns the owned pointer that holds an address, for the first field of a raw buffer or a raw allocation.
    fn memory_owner(
        &mut self,
        aggregate: bray_symbols::TypeId,
        address: PointerValue<'context>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let owner = self.aggregate_fields(aggregate)[0].ty();

        self.construct_positional_product(owner, &[address.into()])
    }

    pub(super) fn load_owned_memory(
        &mut self,
        owner: &bray_ir::MirOperand,
        owner_type: bray_symbols::TypeId,
        field_count: usize,
        name: &str,
    ) -> Result<LoadedMemoryAggregate<'context>, CodegenFailure> {
        let owner = self.memory_pointer(owner)?;

        let value_type = self
            .type_mapping(owner_type)
            .and_then(|mapping| match mapping.kind() {
                CodegenTypeKind::Pointer { target, .. } => Some(*target),
                _ => None,
            })
            .unwrap_or_else(|| panic!("owned-memory operand type {owner_type:?} must map to a pointer"));

        let fields = self
            .type_mapping(value_type)
            .and_then(|mapping| match mapping.kind() {
                CodegenTypeKind::Aggregate(fields) => Some(fields),
                _ => None,
            })
            .unwrap_or_else(|| panic!("owned-memory pointee type {value_type:?} must map to an aggregate"));

        assert_eq!(
            fields.len(),
            field_count,
            "owned-memory pointee type {value_type:?} has the wrong field count"
        );

        let llvm_type = self.types.map(value_type)?;
        let value = llvm(self.builder.build_load(llvm_type, owner, name))?;

        Ok((owner, llvm_type, value, Arc::clone(fields)))
    }

    pub(super) fn observe_memory_allocation(&self, bytes: IntValue<'context>) -> Result<(), CodegenFailure> {
        if self.request.options().runtime_observations() != bray_codegen::RuntimeObservationMode::Memory {
            return Ok(());
        }

        let continued = if let Some(context) = self.pending_call_panic_report_context {
            let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

            let state_pointer = llvm(self.builder.build_struct_gep(ty, context, 0, "memory.allocation.outcome.state"))?;

            let state = llvm(self.builder.build_load(
                self.types.context().i32_type(),
                state_pointer,
                "memory.allocation.outcome.state",
            ))?
            .into_int_value();

            let completed =
                native_run_state_is(&self.builder, state, NativeRunState::COMPLETED, "memory.allocation.completed")?;

            let function = self
                .builder
                .get_insert_block()
                .and_then(inkwell::basic_block::BasicBlock::get_parent)
                .expect("checked MIR memory translation requires an established mapping or value");

            let observe = self.types.context().append_basic_block(function, "memory.allocation.observe");

            let continued = self.types.context().append_basic_block(function, "memory.allocation.continue");

            llvm(self.builder.build_conditional_branch(completed, observe, continued))?;

            self.builder.position_at_end(observe);

            Some(continued)
        } else {
            None
        };

        self.observe_memory_operation(
            bray_runtime_abi::MEMORY_ALLOCATION_OBSERVATION_SYMBOL,
            bytes,
            "memory.observe.allocation",
        )?;

        if let Some(continued) = continued {
            llvm(self.builder.build_unconditional_branch(continued))?;
            self.builder.position_at_end(continued);
        }

        Ok(())
    }

    pub(super) fn observe_memory_copy(&self, bytes: IntValue<'context>) -> Result<(), CodegenFailure> {
        self.observe_memory_operation(bray_runtime_abi::MEMORY_COPY_OBSERVATION_SYMBOL, bytes, "memory.observe.copy")
    }

    fn observe_memory_operation(
        &self,
        symbol: &str,
        value: IntValue<'context>,
        name: &str,
    ) -> Result<(), CodegenFailure> {
        if self.request.options().runtime_observations() != bray_codegen::RuntimeObservationMode::Memory {
            return Ok(());
        }

        let integer = self.pointer_integer_type();

        let function = self.module.get_function(symbol).unwrap_or_else(|| {
            self.module
                .add_function(symbol, self.types.context().void_type().fn_type(&[integer.into()], false), None)
        });

        llvm(self.builder.build_call(function, &[value.into()], name))?;

        Ok(())
    }

    pub(super) fn memory_pointer(
        &mut self,
        operand: &bray_ir::MirOperand,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        self.operand(operand).map(|value| {
            pointer_value(value).expect("checked MIR memory translation requires an established mapping or value")
        })
    }

    pub(super) fn pointer_sized_memory_operand(
        &mut self,
        operand: &bray_ir::MirOperand,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        let value = self.operand(operand)?;

        self.pointer_sized_integer(value)
    }

    pub(super) fn pointer_address(
        &self,
        pointer: PointerValue<'context>,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        llvm(
            self.builder
                .build_ptr_to_int(pointer, self.pointer_integer_type(), "memory.address"),
        )
    }

    pub(in crate::translation::unit) fn pointer_integer_type(&self) -> inkwell::types::IntType<'context> {
        self.types.context().ptr_sized_int_type(self.types.target_data(), None)
    }

    pub(super) fn memory_layout(&self, ty: bray_symbols::TypeId) -> bray_target::TargetValueLayout {
        self.type_mapping(ty)
            .and_then(bray_codegen::CodegenTypeMapping::layout)
            .expect("memory operation types must have represented codegen layouts")
    }
}
