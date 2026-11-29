use bray_codegen::{CodegenCallableSignature, CodegenFailure, CodegenResultMapping};
use bray_ir::{MirEdge, MirOperand, MirOperation};
use inkwell::values::{BasicValueEnum, FunctionValue, PointerValue};

use super::core::UnitTranslator;
use super::support::{llvm, native_run_outcome_value, native_run_state_is, pointer_value};

use bray_runtime_abi::NativeRunState;

pub(super) fn incoming_panic_report_context<'context>(
    function: FunctionValue<'context>,
    signature: &CodegenCallableSignature,
) -> Option<PointerValue<'context>> {
    if !signature.has_panic_report_context() {
        return None;
    }

    function
        .get_last_param()
        .and_then(pointer_value)
        .map(Some)
        .expect("a callable with panic-report context must have a pointer context parameter")
}

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(in crate::translation::unit) fn native_source_anchor(
        &self,
        operation: bray_ir::MirOperationId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let source = self
            .unit
            .operation(operation)
            .map(MirOperation::source)
            .expect("checked MIR effect translation requires an established mapping or value");

        let namespace = self
            .request
            .unit()
            .compatibility(self.instance.key())
            .expect("translated instance must have a package compatibility")
            .source_namespace();

        Ok(
            crate::native::mir_source_anchor_value(self.types.context(), namespace, Some(source))
                .into(),
        )
    }

    pub(super) fn translate_normal_call_report(
        &mut self,
        completed: &MirEdge,
        report: &bray_ir::MirPlace,
    ) -> Result<(), CodegenFailure> {
        let context = self
            .pending_call_panic_report_context
            .take()
            .expect("a normal report transfer has its preceding call outcome context");

        let (source, moved_reports) = self.take_control_source()?;

        let destination =
            self.route_call_completion(completed, Some(report), context, &moved_reports)?;

        self.builder.position_at_end(source);
        llvm(self.builder.build_unconditional_branch(destination))?;

        Ok(())
    }

    pub(super) fn translate_panic_propagation(
        &mut self,
        report: &MirOperand,
        runtime: bray_ir::MirRuntimeReference,
    ) -> Result<(), CodegenFailure> {
        if self.propagate_report_slot(NativeRunState::PANICKED, report, runtime)? {
            return Ok(());
        }

        let report = self.operand(report)?;

        self.clear_moved_reports()?;

        self.propagate_failure(NativeRunState::PANICKED, report, runtime)
    }

    pub(super) fn translate_cancellation_propagation(
        &mut self,
        report: &MirOperand,
    ) -> Result<(), CodegenFailure> {
        let runtime = bray_ir::MirRuntimeReference::new(
            bray_runtime_interface::RuntimeAbiRole::PanicPropagation,
            self.unit.target().runtime_abi(),
        );

        if self.propagate_report_slot(NativeRunState::CANCELLED, report, runtime)? {
            return Ok(());
        }

        let report = self.operand(report)?;

        self.clear_moved_reports()?;

        self.propagate_failure(NativeRunState::CANCELLED, report, runtime)
    }

    /// Copies a moved report slot straight into the incoming outcome instead of materializing
    /// the report as a value. Units without an outcome consume the slot in place. Returns
    /// false when the report is not a slot.
    fn propagate_report_slot(
        &mut self,
        state: NativeRunState,
        report: &MirOperand,
        runtime: bray_ir::MirRuntimeReference,
    ) -> Result<bool, CodegenFailure> {
        let MirOperand::Move(place) = report else {
            return Ok(false);
        };

        if self.frame_broadcast {
            return Ok(false);
        }

        let Some(context) = self.panic_report_context else {
            if self.frame_context.is_some() {
                return Ok(false);
            }

            let source = self.place(place)?;

            self.consume_failure_report(source, runtime)?;

            return Ok(true);
        };

        let layout = self
            .type_mapping(place.ty())
            .and_then(bray_codegen::CodegenTypeMapping::layout)
            .expect("propagated panic reports have represented codegen layouts");

        let alignment =
            crate::conversion::target_value(layout.alignment().get(), "panic_report_alignment")?;

        let source = self.place(place)?;
        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        // The resident report already rests in the outcome. Only its header changes.
        if self.is_resident_report(place) {
            let state_field = llvm(self.builder.build_struct_gep(ty, context, 0, "outcome.state"))?;

            let payload_field =
                llvm(self.builder.build_struct_gep(ty, context, 1, "outcome.payload"))?;

            llvm(self.builder.build_store(
                state_field,
                self.types
                    .context()
                    .i32_type()
                    .const_int(u64::from(state.code()), false),
            ))?;

            llvm(
                self.builder
                    .build_store(payload_field, self.types.context().i64_type().const_zero()),
            )?;

            self.clear_moved_reports()?;
            self.return_propagated_outcome()?;

            return Ok(true);
        }

        crate::translation::panic::clear_outcome_slot(
            self.types.context(),
            &self.builder,
            self.request.target(),
            context,
        )?;

        let state_field = llvm(self.builder.build_struct_gep(ty, context, 0, "outcome.state"))?;

        llvm(self.builder.build_store(
            state_field,
            self.types
                .context()
                .i32_type()
                .const_int(u64::from(state.code()), false),
        ))?;

        let destination = llvm(self.builder.build_struct_gep(ty, context, 2, "outcome.report"))?;

        llvm(self.builder.build_memcpy(
            destination,
            alignment,
            source,
            alignment,
            self.pointer_integer_type().const_int(layout.size(), false),
        ))?;

        // The moved slot owns nothing once its report reaches the caller's outcome.
        crate::translation::panic::clear_report_slot(self.types.context(), &self.builder, source)?;
        self.clear_moved_reports()?;
        self.return_propagated_outcome()?;

        Ok(true)
    }

    /// Consumes an abnormal report slot and terminates. A fixed native result cannot carry
    /// abnormal completion back to its caller.
    pub(in crate::translation::unit) fn consume_failure_report(
        &mut self,
        report: inkwell::values::PointerValue<'context>,
        runtime: bray_ir::MirRuntimeReference,
    ) -> Result<(), CodegenFailure> {
        self.clear_moved_reports()?;
        self.invoke_runtime(runtime, &[report.into()])?;
        llvm(self.builder.build_unreachable())?;

        Ok(())
    }

    /// Returns whether direct panics publish straight into the incoming outcome.
    pub(in crate::translation::unit) fn outcome_receives_direct_panics(&self) -> bool {
        self.panic_report_context.is_some() && !self.frame_broadcast && self.frame_context.is_none()
    }

    /// Returns the incoming outcome report when a direct panic can construct into it.
    pub(in crate::translation::unit) fn direct_panic_outcome_report(
        &self,
    ) -> Result<Option<inkwell::values::PointerValue<'context>>, CodegenFailure> {
        let Some(context) = self
            .panic_report_context
            .filter(|_| self.outcome_receives_direct_panics())
        else {
            return Ok(None);
        };

        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        llvm(self.builder.build_struct_gep(ty, context, 2, "outcome.report")).map(Some)
    }

    /// Completes a direct panic whose report was constructed in the incoming outcome.
    pub(in crate::translation::unit) fn return_direct_panic(&mut self) -> Result<(), CodegenFailure> {
        let context = self
            .panic_report_context
            .expect("a direct panic constructs into the incoming outcome");

        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());
        let state = llvm(self.builder.build_struct_gep(ty, context, 0, "outcome.state"))?;
        let payload = llvm(self.builder.build_struct_gep(ty, context, 1, "outcome.payload"))?;

        llvm(self.builder.build_store(
            state,
            self.types
                .context()
                .i32_type()
                .const_int(u64::from(NativeRunState::PANICKED.code()), false),
        ))?;

        llvm(
            self.builder
                .build_store(payload, self.types.context().i64_type().const_zero()),
        )?;

        self.clear_moved_reports()?;

        self.return_propagated_outcome()
    }

    pub(in crate::translation::unit) fn propagate_failure(
        &mut self,
        state: NativeRunState,
        report: BasicValueEnum<'context>,
        runtime: bray_ir::MirRuntimeReference,
    ) -> Result<(), CodegenFailure> {
        let progress = match state {
            NativeRunState::PANICKED => bray_runtime_abi::NativeFrameProgressKind::PANICKED,
            NativeRunState::CANCELLED => bray_runtime_abi::NativeFrameProgressKind::CANCELLED,
            _ => panic!("failure propagation requires panic or cancellation, got {state:?}"),
        };

        if self.frame_broadcast {
            self.return_broadcast_outcome(progress, report)?;
        } else if let Some(context) = self.panic_report_context {
            let outcome = native_run_outcome_value(
                self.types.context(),
                &self.builder,
                self.request.target(),
                state,
                None,
                Some(report),
            )?;

            llvm(self.builder.build_store(context, outcome))?;
            self.return_propagated_outcome()?;
        } else {
            // A fixed native result cannot carry abnormal completion. Consume the report
            // and terminate instead of returning a value or unwinding through its caller.
            self.invoke_runtime(runtime, &[report])?;
            llvm(self.builder.build_unreachable())?;
        }

        Ok(())
    }

    pub(super) fn translate_call_panic(
        &mut self,
        block: bray_ir::MirBlockId,
        completed: &MirEdge,
        completed_report: Option<&bray_ir::MirPlace>,
        panicked: &bray_ir::MirCallFailureEdge,
        cancelled_edge: &bray_ir::MirCallFailureEdge,
    ) -> Result<(), CodegenFailure> {
        let admission = self
            .unit
            .block(block)
            .and_then(|block| block.operations().last())
            .copied()
            .filter(|id| {
                self.unit.operation(*id).is_some_and(|operation| {
                    matches!(
                        operation.kind(),
                        bray_ir::MirOperationKind::AdmitOutgoing { .. }
                    )
                })
            });

        if let Some(operation) = admission
            && self.outgoing_capacity(operation) == 0
        {
            return self.translate_goto(completed);
        }

        let context = self
            .pending_call_panic_report_context
            .take()
            .unwrap_or_else(|| {
                panic!(
                    "checked call outcome in {:?} block {block:?} has no preceding call context",
                    self.unit.key()
                )
            });

        if let Some(incoming) = self
            .panic_report_context
            .filter(|_| !self.resident_report_may_be_live())
        {
            assert_eq!(
                context, incoming,
                "checked calls must reuse the incoming outcome context"
            );
        }

        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        let state_pointer =
            llvm(
                self.builder
                    .build_struct_gep(ty, context, 0, "call.outcome.state"),
            )?;

        let state = llvm(self.builder.build_load(
            self.types.context().i32_type(),
            state_pointer,
            "call.outcome.state",
        ))?
        .into_int_value();

        let (_, moved_reports) = self.take_control_source()?;

        if !super::edge::empty_unreachable_target(self.unit, cancelled_edge.target()) {
            let cancelled = native_run_state_is(
                &self.builder,
                state,
                NativeRunState::CANCELLED,
                "call.cancelled",
            )?;

            let function = self.function;

            let propagate_cancellation = self
                .types
                .context()
                .append_basic_block(function, "call.propagate_cancellation");

            let inspect_panic = self
                .types
                .context()
                .append_basic_block(function, "call.inspect_panic");

            crate::translation::panic::build_failure_branch(
                self.types.context(),
                &self.builder,
                cancelled,
                propagate_cancellation,
                inspect_panic,
            )?;

            self.builder.position_at_end(propagate_cancellation);

            let cancellation_route = self.route_call_failure(
                cancelled_edge,
                context,
                NativeRunState::CANCELLED,
                &moved_reports,
            )?;

            self.builder.position_at_end(propagate_cancellation);
            llvm(self.builder.build_unconditional_branch(cancellation_route))?;
            self.builder.position_at_end(inspect_panic);
        }

        // A proven-complete call has no panic route. Its report stays in the
        // empty context instead of being copied into a local before `unreachable`.
        if super::edge::empty_unreachable_target(self.unit, panicked.target()) {
            let (source, _) = self.take_control_source()?;

            let completed_route =
                self.route_call_completion(completed, completed_report, context, &moved_reports)?;

            self.builder.position_at_end(source);
            llvm(self.builder.build_unconditional_branch(completed_route))?;

            return Ok(());
        }

        let pending = native_run_state_is(
            &self.builder,
            state,
            NativeRunState::PANICKED,
            "call.panicked",
        )?;

        let (source, _) = self.take_control_source()?;

        let completed_route =
            self.route_call_completion(completed, completed_report, context, &moved_reports)?;

        let panicked_route =
            self.route_call_failure(panicked, context, NativeRunState::PANICKED, &moved_reports)?;

        self.builder.position_at_end(source);

        crate::translation::panic::build_failure_branch(
            self.types.context(),
            &self.builder,
            pending,
            panicked_route,
            completed_route,
        )?;

        Ok(())
    }

    pub(super) fn return_propagated_outcome(&mut self) -> Result<(), CodegenFailure> {
        let source = self
            .builder
            .get_insert_block()
            .expect("checked MIR translation requires an established mapping or value");

        assert_eq!(
            source.get_parent(),
            Some(self.function),
            "propagation returns must belong to their function"
        );

        if let Some(destination) = self.propagated_outcome_return {
            llvm(self.builder.build_unconditional_branch(destination))?;

            return Ok(());
        }

        let destination = self
            .types
            .context()
            .append_basic_block(self.function, "outcome.propagated");

        // The shared epilogue has no call-site location. Keep path-specific moves and outcome stores in their routes.
        let builder = self.types.context().create_builder();

        builder.position_at_end(destination);

        match self.signature.result() {
            CodegenResultMapping::Void => {
                llvm(builder.build_return(None))?;
            }
            CodegenResultMapping::Direct {
                ty,
                coercion,
                attributes,
                ..
            } => {
                let result = match coercion {
                    Some(coercion) => self.types.coercion_result_type(coercion)?,
                    None => self.types.map(*ty)?,
                };

                let value = if self.signature.abi() == bray_symbols::CallableAbi::Bray
                    && attributes.is_empty()
                {
                    // The caller inspects the outcome before observing a language result.
                    // A fabricated zero can otherwise masquerade as successful zero progress.
                    super::support::undefined_value(result)
                } else {
                    result.const_zero()
                };

                llvm(builder.build_return(Some(&value)))?;
            }
            CodegenResultMapping::Indirect { pointee, .. } => {
                if self.signature.abi() != bray_symbols::CallableAbi::Bray {
                    let destination = self
                        .function
                        .get_first_param()
                        .and_then(pointer_value)
                        .expect("checked MIR translation requires an established mapping or value");

                    llvm(builder.build_store(destination, self.types.map(*pointee)?.const_zero()))?;
                }

                llvm(builder.build_return(None))?;
            }
        }

        self.propagated_outcome_return = Some(destination);

        llvm(self.builder.build_unconditional_branch(destination))?;

        Ok(())
    }
}
