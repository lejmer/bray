use bray_codegen::{CodegenCallableSignature, CodegenFailure, CodegenResultMapping};
use bray_ir::{MirCallReportEdge, MirEdge, MirOperand, MirOperation, MirSourceAnchor};
use inkwell::module::Linkage;
use inkwell::values::{BasicValueEnum, FunctionValue, PointerValue, UnnamedAddress};

use super::core::UnitTranslator;
use super::merge::ResultReturn;
use super::support::{insert_value, llvm, native_run_outcome_value, native_run_state_is, pointer_value};
use crate::translation::clear_storage;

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

        let source = match source {
            MirSourceAnchor::Source(_) => {
                let namespace = self
                    .request
                    .unit()
                    .compatibility(self.instance.key())
                    .expect("translated instance must have a package compatibility")
                    .source_namespace();

                let (span, version) = self
                    .request
                    .mappings()
                    .operation(self.instance.key(), operation)
                    .and_then(bray_codegen::CodegenOperationMapping::source)
                    .expect("an operation that reports its source has the text of that source");

                Some((namespace, span, version))
            }
            MirSourceAnchor::ImportedSource { namespace, span, version, .. } => Some((*namespace, *span, *version)),
            MirSourceAnchor::ExecutableHost(_)
            | MirSourceAnchor::GeneratedHelper(_)
            | MirSourceAnchor::CompilerProvidedCallable(_)
            | MirSourceAnchor::ImportedExecutable(_) => None,
        };

        Ok(crate::native::mir_source_anchor_value(self.types.context(), source).into())
    }

    /// Reports a cleanup failure that no code receives. The runtime reads the failure in its place, which keeps it.
    pub(super) fn report_cleanup_incident(
        &mut self,
        operation: bray_ir::MirOperationId,
        incident: &bray_ir::MirPlace,
        runtime: bray_ir::MirRuntimeReference,
    ) -> Result<(), CodegenFailure> {
        let payload = self.place(incident)?;

        let format = self
            .request
            .mappings()
            .operation(self.instance.key(), operation)
            .and_then(bray_codegen::CodegenOperationMapping::cleanup_report_format)
            .expect("a reported failure has the format of its report");

        let context = self.types.context();
        let usize = crate::native::pointer_integer_type(context, self.types.target());
        let text = context.const_string(format, false);
        let global = self.module.add_global(text.get_type(), None, "cleanup.report.format");

        global.set_linkage(Linkage::Private);
        global.set_constant(true);
        global.set_unnamed_address(UnnamedAddress::Global);
        global.set_initializer(&text);

        let payload = self
            .builder
            .build_ptr_to_int(payload, usize, "incident.payload")
            .map_err(CodegenFailure::backend_library)?;

        let length = usize.const_int(format.len() as u64, false);

        let fields: [BasicValueEnum<'context>; 3] = [
            payload.into(),
            global.as_pointer_value().into(),
            length.into(),
        ];

        let mut record = context
            .struct_type(&fields.map(|field| field.get_type()), false)
            .const_zero()
            .into();

        for (index, field) in fields.into_iter().enumerate() {
            record = insert_value(&self.builder, record, field, index)?;
        }

        let address = self.allocate_temporary(record.get_type(), "incident.record")?;

        self.builder
            .build_store(address, record)
            .map_err(CodegenFailure::backend_library)?;

        let status = self
            .invoke_native_runtime(runtime, &[address.into()])?
            .expect("incident reporting returns its status");

        crate::translation::require_runtime_success(
            self.module,
            self.types.context(),
            &self.builder,
            status,
            "incident.report",
        )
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

    pub(super) fn translate_cancellation_propagation(&mut self, report: &MirOperand) -> Result<(), CodegenFailure> {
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

        let alignment = crate::conversion::target_value(
            layout.alignment().get(),
            bray_diagnostics::DiagnosticTargetConstraint::PanicReportAlignment,
        )?;

        let source = self.place(place)?;
        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        // The resident report already rests in the outcome. Only its header changes.
        if self.is_resident_report(place) {
            let state_field = llvm(self.builder.build_struct_gep(ty, context, 0, "outcome.state"))?;

            let payload_field = llvm(self.builder.build_struct_gep(ty, context, 1, "outcome.payload"))?;

            llvm(self.builder.build_store(
                state_field,
                self.types.context().i32_type().const_int(u64::from(state.code()), false),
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
            self.types.context().i32_type().const_int(u64::from(state.code()), false),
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
        let Some(context) = self.panic_report_context.filter(|_| self.outcome_receives_direct_panics()) else {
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

        llvm(
            self.builder.build_store(
                state,
                self.types
                    .context()
                    .i32_type()
                    .const_int(u64::from(NativeRunState::PANICKED.code()), false),
            ),
        )?;

        llvm(self.builder.build_store(payload, self.types.context().i64_type().const_zero()))?;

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

    /// Returns whether a block ends with the admission of an owner that needs no cleanup capacity.
    pub(super) fn ends_with_empty_admission(&self, block: bray_ir::MirBlockId) -> bool {
        self.unit
            .block(block)
            .and_then(|block| block.operations().last())
            .is_some_and(|id| {
                self.unit.operation(*id).is_some_and(|operation| {
                    matches!(operation.kind(), bray_ir::MirOperationKind::AdmitOutgoing { .. })
                }) && self.outgoing_capacity(*id) == 0
            })
    }

    /// Continues after a call at `completed`, or at the edge of the report, panic or cancellation that it left.
    ///
    /// A call that completes without a report passes a single test.
    pub(super) fn translate_call_outcome(
        &mut self,
        completed: &MirEdge,
        panicked: &MirCallReportEdge,
        cancelled: &MirCallReportEdge,
    ) -> Result<(), CodegenFailure> {
        let context = self
            .pending_call_panic_report_context
            .take()
            .unwrap_or_else(|| panic!("checked call outcome in {:?} has no preceding call context", self.unit.key()));

        if let Some(incoming) = self.panic_report_context.filter(|_| !self.resident_report_may_be_live()) {
            assert_eq!(context, incoming, "checked calls must reuse the incoming outcome context");
        }

        let possible = |edge: &&MirCallReportEdge| !super::edge::empty_unreachable_target(self.unit, edge.target());

        let exits = [
            (cancelled, NativeRunState::CANCELLED),
            (panicked, NativeRunState::PANICKED),
        ]
        .into_iter()
        .filter(|(edge, _)| possible(edge))
        .collect::<Vec<_>>();

        let ty = crate::native::run_outcome_type(self.types.context(), self.request.target());

        let state = if exits.is_empty() {
            None
        } else {
            let pointer = llvm(self.builder.build_struct_gep(ty, context, 0, "call.outcome.state"))?;

            let state = llvm(
                self.builder
                    .build_load(self.types.context().i32_type(), pointer, "call.outcome.state"),
            )?;

            Some(state.into_int_value())
        };

        let failed = match state {
            Some(state) => {
                let finished = native_run_state_is(&self.builder, state, NativeRunState::COMPLETED, "call.completed")?;

                Some((state, llvm(self.builder.build_not(finished, "call.failed"))?))
            }
            None => None,
        };

        let (source, moved_reports) = self.take_control_source()?;

        let completed = self.route_edge(completed, "call.completed", &moved_reports)?;

        let Some((state, failed)) = failed else {
            self.builder.position_at_end(source);
            llvm(self.builder.build_unconditional_branch(completed))?;

            return Ok(());
        };

        let (last, tested) = exits.split_last().expect("a failed call outcome has an edge");

        let mut inspect = self.route_call_exit(last, context, &moved_reports)?;

        for exit in tested.iter().rev() {
            let route = self.route_call_exit(exit, context, &moved_reports)?;

            let test = self.types.context().append_basic_block(self.function, "call.outcome.inspect");

            self.builder.position_at_end(test);

            let matches = native_run_state_is(&self.builder, state, exit.1, "call.outcome.matches")?;

            llvm(self.builder.build_conditional_branch(matches, route, inspect))?;

            inspect = test;
        }

        self.builder.position_at_end(source);

        crate::translation::panic::build_failure_branch(self.types.context(), &self.builder, failed, inspect, completed)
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

        let destination = self.types.context().append_basic_block(self.function, "outcome.propagated");

        // The shared epilogue has no call-site location. Keep path-specific moves and outcome stores in their routes.
        let builder = self.types.context().create_builder();

        builder.position_at_end(destination);

        match self.signature.result() {
            CodegenResultMapping::Void => {
                llvm(builder.build_return(None))?;
            }
            CodegenResultMapping::Direct { ty, coercion, attributes, .. } => {
                let result = match coercion {
                    Some(coercion) => self.types.coercion_result_type(coercion)?,
                    None => self.types.map(*ty)?,
                };

                let value = if self.signature.abi() == bray_symbols::CallableAbi::Bray && attributes.is_empty() {
                    // The caller inspects the outcome before observing a language result.
                    // A fabricated zero can otherwise masquerade as successful zero progress.
                    super::support::undefined_value(result)
                } else {
                    result.const_zero()
                };

                ResultReturn::of(&mut self.result_return, self.function, result)?.leave(&builder, value)?;
            }
            CodegenResultMapping::Indirect { pointee, .. } => {
                if self.signature.abi() != bray_symbols::CallableAbi::Bray {
                    let destination = self
                        .function
                        .get_first_param()
                        .and_then(pointer_value)
                        .expect("checked MIR translation requires an established mapping or value");

                    let result = self.types.map(*pointee)?;

                    clear_storage(&builder, self.types, destination, result)?;
                }

                llvm(builder.build_return(None))?;
            }
        }

        self.propagated_outcome_return = Some(destination);

        llvm(self.builder.build_unconditional_branch(destination))?;

        Ok(())
    }
}
