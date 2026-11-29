use super::super::core::UnitTranslator;
use super::super::support::llvm;
use bray_codegen::{CodegenCallableSignature, CodegenFailure, CodegenHelperMapping};
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn boundary_panic_report_context(
        &mut self,
        signature: &CodegenCallableSignature,
    ) -> Result<Option<PointerValue<'context>>, CodegenFailure> {
        if !signature.has_panic_report_context() {
            return Ok(None);
        }

        // Boundary failures propagate without cleanup, so the callee can publish
        // straight into this unit's outcome instead of a local copy.
        if let Some(context) = self.forwarded_outcome_context() {
            return Ok(Some(context));
        }

        self.local_call_outcome().map(Some)
    }

    /// Returns the incoming outcome context when abnormal completion returns through it.
    fn forwarded_outcome_context(&self) -> Option<PointerValue<'context>> {
        self.panic_report_context
            .filter(|_| !self.frame_broadcast && !self.resident_report_may_be_live())
    }

    pub(super) fn checked_panic_report_context(
        &mut self,
        signature: &CodegenCallableSignature,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        if !signature.has_panic_report_context() {
            panic!("checked MIR call translation violated an established compiler contract");
        }

        self.checked_call_panic_report_context()
    }

    pub(in crate::translation::unit) fn allocate_panic_report_context(
        &mut self,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());
        let context = self.allocate_temporary(ty, "call.panic.report.context")?;

        self.clear_outcome_slot(context)?;

        Ok(context)
    }

    pub(in crate::translation::unit) fn propagate_boundary_call_panic(
        &mut self,
        context: PointerValue<'context>,
    ) -> Result<(), CodegenFailure> {
        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        if self.forwarded_outcome_context() == Some(context) {
            return self.return_forwarded_outcome(context);
        }

        if self.panic_report_context.is_none()
            && !self.frame_broadcast
            && self.frame_context.is_none()
        {
            return self.consume_boundary_failure(context);
        }

        let (report, continued, cancelled) = crate::translation::branch_on_pending_outcome(
            self.types.context(),
            &self.builder,
            ty,
            context,
        )?;

        let runtime = bray_ir::MirRuntimeReference::new(
            bray_runtime_interface::RuntimeAbiRole::PanicPropagation,
            self.unit.target().runtime_abi(),
        );

        self.propagate_failure(bray_runtime_abi::NativeRunState::PANICKED, report, runtime)?;

        self.builder.position_at_end(cancelled);

        self.propagate_failure(bray_runtime_abi::NativeRunState::CANCELLED, report, runtime)?;

        self.builder.position_at_end(continued);

        Ok(())
    }

    /// Consumes a boundary failure in place when this unit has no outcome to publish it to.
    fn consume_boundary_failure(
        &mut self,
        context: PointerValue<'context>,
    ) -> Result<(), CodegenFailure> {
        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        let state_pointer = llvm(self.builder.build_struct_gep(ty, context, 0, "call.outcome.state"))?;

        let state = llvm(self.builder.build_load(
            self.types.context().i32_type(),
            state_pointer,
            "call.outcome.state",
        ))?
        .into_int_value();

        let completed = super::super::native_run_state_is(
            &self.builder,
            state,
            bray_runtime_abi::NativeRunState::COMPLETED,
            "call.completed",
        )?;

        let failed = llvm(self.builder.build_not(completed, "call.failed"))?;

        let consume = self
            .types
            .context()
            .append_basic_block(self.function, "call.outcome.consume");

        let continued = self
            .types
            .context()
            .append_basic_block(self.function, "call.outcome.continue");

        crate::translation::panic::build_failure_branch(
            self.types.context(),
            &self.builder,
            failed,
            consume,
            continued,
        )?;

        self.builder.position_at_end(consume);

        let report = llvm(self.builder.build_struct_gep(ty, context, 2, "call.outcome.report"))?;

        let runtime = bray_ir::MirRuntimeReference::new(
            bray_runtime_interface::RuntimeAbiRole::PanicPropagation,
            self.unit.target().runtime_abi(),
        );

        self.consume_failure_report(report, runtime)?;
        self.builder.position_at_end(continued);

        Ok(())
    }

    /// Returns when the callee published abnormal completion into the incoming context.
    fn return_forwarded_outcome(
        &mut self,
        context: PointerValue<'context>,
    ) -> Result<(), CodegenFailure> {
        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        let state_pointer = llvm(self.builder.build_struct_gep(ty, context, 0, "call.outcome.state"))?;

        let state = llvm(self.builder.build_load(
            self.types.context().i32_type(),
            state_pointer,
            "call.outcome.state",
        ))?
        .into_int_value();

        let completed = super::super::native_run_state_is(
            &self.builder,
            state,
            bray_runtime_abi::NativeRunState::COMPLETED,
            "call.completed",
        )?;

        let failed = llvm(self.builder.build_not(completed, "call.failed"))?;

        let propagate = self
            .types
            .context()
            .append_basic_block(self.function, "call.outcome.forward");

        let continued = self
            .types
            .context()
            .append_basic_block(self.function, "call.outcome.continue");

        crate::translation::panic::build_failure_branch(
            self.types.context(),
            &self.builder,
            failed,
            propagate,
            continued,
        )?;

        self.builder.position_at_end(propagate);
        self.return_propagated_outcome()?;
        self.builder.position_at_end(continued);

        Ok(())
    }

    pub(in crate::translation::unit) fn aligned_alloca(
        &mut self,
        pointee: bray_symbols::TypeId,
        alignment: u64,
        name: &str,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let pointee = self.types.map(pointee)?;
        let alignment = crate::conversion::target_value(alignment, "allocation_alignment")?;

        crate::translation::allocate_aligned_temporary(
            self.types.context(),
            &self.builder,
            pointee,
            alignment,
            name,
        )
    }
    pub(in crate::translation::unit) fn invoke_operation_helper(
        &mut self,
        operation: bray_ir::MirOperationId,
        helper: &CodegenHelperMapping,
        arguments: &[BasicValueEnum<'context>],
    ) -> Result<Option<BasicValueEnum<'context>>, CodegenFailure> {
        let context = if self.checked_call_operations.contains(&operation) {
            let context = self.checked_call_panic_report_context()?;

            self.set_pending_call_context(context)?;

            Some(context)
        } else {
            None
        };

        if helper.symbol().is_none() {
            return Ok(None);
        }

        match context {
            Some(context) => {
                self.invoke_helper_with_panic_report_context(helper, arguments, context)
            }
            None => self.invoke_helper(helper, arguments),
        }
    }

    pub(in crate::translation::unit) fn invoke_helper_with_panic_report_context(
        &mut self,
        helper: &CodegenHelperMapping,
        arguments: &[BasicValueEnum<'context>],
        context: PointerValue<'context>,
    ) -> Result<Option<BasicValueEnum<'context>>, CodegenFailure> {
        let key = helper
            .symbol()
            .expect("checked MIR call translation requires an established mapping or value");

        let symbol = self
            .request
            .mappings()
            .symbol(key)
            .expect("checked MIR call translation requires an established mapping or value");

        let function = self
            .module
            .get_function(symbol.name().as_str())
            .expect("checked MIR call translation requires an established mapping or value");

        // Owning the signature releases the immutable mapping borrow before invocation mutates
        // translation state.
        let signature = symbol.signature().clone();

        self.invoke_function_with_panic_report_context(
            function,
            &signature,
            arguments,
            "call.helper",
            Some(context),
        )
    }

    pub(in crate::translation::unit) fn set_pending_call_context(
        &mut self,
        context: PointerValue<'context>,
    ) -> Result<(), CodegenFailure> {
        if self
            .pending_call_panic_report_context
            .replace(context)
            .is_some()
        {
            panic!("checked MIR call translation violated an established compiler contract");
        }

        Ok(())
    }

    pub(in crate::translation::unit) fn checked_call_panic_report_context(
        &mut self,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        match self.panic_report_context {
            Some(context) if !self.resident_report_may_be_live() => Ok(context),
            _ => self.local_call_outcome(),
        }
    }

    /// Returns this unit's own outcome for calls that cannot use the incoming one. Each call
    /// leaves its outcome empty again, so one context cleared at entry serves every call.
    /// Frames resume at several entries, so they clear a context at each call instead.
    pub(in crate::translation::unit) fn local_call_outcome(
        &mut self,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        use inkwell::values::BasicValue;

        if self.frame_context.is_some() {
            return self.allocate_panic_report_context();
        }

        if let Some(context) = self.local_call_outcome {
            return Ok(context);
        }

        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());
        let context = self.allocate_temporary(ty, "call.panic.report.context")?;

        let allocation = context
            .as_instruction_value()
            .expect("a local outcome is an allocation");

        let builder = self.types.context().create_builder();

        match allocation.get_next_instruction() {
            Some(next) => builder.position_before(&next),
            None => builder.position_at_end(
                allocation
                    .get_parent()
                    .expect("a local outcome allocation belongs to the entry block"),
            ),
        }

        crate::translation::panic::clear_outcome_slot(
            self.types.context(),
            &builder,
            self.request.target(),
            context,
        )?;

        self.local_call_outcome = Some(context);

        Ok(context)
    }
}
