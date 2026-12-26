use super::core::UnitTranslator;
use bray_codegen::{CodegenCleanupRequirement, CodegenFailure};
use bray_ir::{MirOperationId, MirRuntimeReference};
use bray_runtime_interface::RuntimeAbiRole;
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    fn outgoing_requirements(&self, operation: MirOperationId) -> &'request [CodegenCleanupRequirement] {
        self.request
            .mappings()
            .operation(self.instance.key(), operation)
            .and_then(bray_codegen::CodegenOperationMapping::outgoing_requirements)
            .expect("checked MIR translation requires outgoing requirements")
    }

    pub(super) fn admit_root_frame(
        &mut self,
        root: &bray_ir::BoundUnitKey,
        outcome: PointerValue<'context>,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let descriptor = crate::mapping::cleanup::storage_descriptor(
            self.module,
            self.request.mappings(),
            self.request.unit().executable_root_instance(root),
        );

        let count = self.pointer_integer_type().const_int(1, false);

        let bundle =
            crate::mapping::cleanup::bundle(&self.builder, descriptor.as_pointer_value(), count, count, self.types)?;

        self.invoke_native_runtime(
            MirRuntimeReference::new(RuntimeAbiRole::OutgoingAdmission, self.unit.target().runtime_abi()),
            &[bundle.into(), outcome.into()],
        )?;

        Ok(bundle)
    }

    pub(super) fn outgoing_capacity(&self, operation: MirOperationId) -> u32 {
        let kind = self
            .unit
            .operation(operation)
            .expect("outgoing operation belongs to the translated unit")
            .kind();

        if matches!(
            kind,
            bray_ir::MirOperationKind::AdmitOutgoing {
                owner: bray_ir::MirOutgoingOwner::FrameFactory(_),
                ..
            } | bray_ir::MirOperationKind::DischargeOutgoing {
                owner: bray_ir::MirOutgoingOwner::FrameFactory(_),
                ..
            }
        ) {
            return 1;
        }

        u32::try_from(self.outgoing_requirements(operation).len())
            .expect("outgoing requirement count must fit native ABI")
    }

    pub(super) fn translate_outgoing(
        &mut self,
        operation: MirOperationId,
        owner: &bray_ir::MirOutgoingOwner,
        runtime: MirRuntimeReference,
    ) -> Result<(), CodegenFailure> {
        let capacity = self.outgoing_capacity(operation);

        if capacity == 0 {
            return Ok(());
        }

        let (descriptors, count) = match owner {
            bray_ir::MirOutgoingOwner::FrameFactory(callee) => {
                let factory = super::support::pointer_value(self.operand(callee)?)
                    .expect("asynchronous callable values retain their immutable factory record");

                (
                    crate::mapping::frame::factory_field(self.types.context(), &self.builder, factory, 1)?,
                    self.pointer_integer_type().const_int(1, false),
                )
            }
            bray_ir::MirOutgoingOwner::Value(_)
            | bray_ir::MirOutgoingOwner::Contents(_)
            | bray_ir::MirOutgoingOwner::Invocation { .. } => crate::mapping::cleanup::descriptors(
                self.module,
                &self.builder,
                self.outgoing_requirements(operation),
                self.types,
            )?,
            bray_ir::MirOutgoingOwner::Held(_) | bray_ir::MirOutgoingOwner::Unused(_) => {
                panic!("expansion replaces {owner:?} before translation")
            }
        };

        let waits = matches!(
            runtime.role(),
            RuntimeAbiRole::WaitingAdmission | RuntimeAbiRole::WaitingDischarge
        )
        .then(|| {
            let waits = self
                .outgoing_requirements(operation)
                .iter()
                .filter(|requirement| requirement.waits())
                .count();

            u64::try_from(waits).expect("the number of waits fits")
        });

        // The task that ends a waiting owner has a record of its own.
        let records = self
            .pointer_integer_type()
            .const_int(u64::from(capacity) + waits.unwrap_or_default(), false);

        let bundle = crate::mapping::cleanup::bundle(&self.builder, descriptors, count, records, self.types)?;

        let mut arguments = vec![bundle.into()];

        if let Some(waits) = waits {
            arguments.push(self.pointer_integer_type().const_int(waits, false).into());
        }

        if matches!(
            runtime.role(),
            RuntimeAbiRole::OutgoingAdmission | RuntimeAbiRole::WaitingAdmission
        ) {
            let context = self.checked_call_panic_report_context()?;

            self.set_pending_call_context(context)?;

            arguments.push(context.into());
        }

        self.invoke_runtime(runtime, &arguments)?;

        Ok(())
    }

    pub(super) fn activate_outgoing_call(
        &mut self,
        operation: MirOperationId,
    ) -> Result<Option<BasicValueEnum<'context>>, CodegenFailure> {
        if self.outgoing_capacity(operation) == 0 {
            return Ok(None);
        }

        let record = self
            .invoke_runtime(
                MirRuntimeReference::new(RuntimeAbiRole::OutgoingActivation, self.unit.target().runtime_abi()),
                &[],
            )?
            .expect("outgoing activation runtime must return its record");

        Ok(Some(record))
    }

    pub(super) fn retire_outgoing_call(
        &mut self,
        record: BasicValueEnum<'context>,
        checks_call_outcome: bool,
    ) -> Result<(), CodegenFailure> {
        let context = self
            .pending_call_panic_report_context
            .expect("checked MIR translation requires an established mapping or value");

        self.invoke_runtime(
            MirRuntimeReference::new(RuntimeAbiRole::OutgoingRetirement, self.unit.target().runtime_abi()),
            &[record, context.into()],
        )?;

        if !checks_call_outcome {
            // Retirement still uses the invocation's outcome when checked guarantees
            // omit a later MIR outcome terminator.
            self.pending_call_panic_report_context = None;
        }

        Ok(())
    }
}
