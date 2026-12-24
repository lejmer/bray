use crate::translation::unit::core::UnitTranslator;
use crate::translation::unit::support::{int_value, llvm};
use bray_codegen::CodegenFailure;
use bray_ir::MirRuntimeReference;
use bray_runtime_abi::NativeEntryFailure;
use bray_runtime_interface::{RuntimeAbiRole, RuntimeCapability};
use inkwell::IntPredicate;
use inkwell::values::{BasicValueEnum, IntValue};

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn initialize_host_runtime(&mut self, runtime: MirRuntimeReference) -> Result<(), CodegenFailure> {
        let returned = if runtime.role() == RuntimeAbiRole::MainThreadLaneStartup {
            let configuration = self.execution_configuration()?;

            self.invoke_native_runtime(runtime, &[configuration])?
        } else {
            self.invoke_native_runtime(runtime, &[])?
        };

        let status = returned
            .and_then(int_value)
            .expect("runtime initialization returns its native status");

        self.require_initialization(status)
    }

    fn execution_configuration(&self) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let bray_ir::MirUnitKind::ExecutableHost(host) = self.unit.kind() else {
            panic!("runtime initialization belongs to an executable host");
        };

        let context = self.types.context();
        let usize = crate::native::pointer_integer_type(context, self.request.target());

        let pointer = context.ptr_type(inkwell::AddressSpace::default()).const_null();

        let capacity = host
            .capacity_limits()
            .tasks()
            .map_or(u64::MAX, |capacity| u64::from(capacity.get()));

        // Local and migratable placement are queue capabilities. Actual worker
        // service demand remains separate from these scalar selection bits.
        // Reachable task lanes select the main-thread bit.
        let capabilities = host
            .runtime_capabilities()
            .iter()
            .copied()
            .chain(
                host.lane_requirements()
                    .iter()
                    .map(|lane| bray_runtime_interface::lane_capability(*lane)),
            )
            .fold(7, |bits, capability| {
                bits | match capability {
                    RuntimeCapability::CooperativeExecution => 1,
                    RuntimeCapability::LocalLanes => 2,
                    RuntimeCapability::MigratableLanes => 4,
                    RuntimeCapability::MainThreadLane => 8,
                    RuntimeCapability::PerformanceObservation | RuntimeCapability::Reactor => 0,
                }
            });

        let configuration_type = crate::native::runtime_configuration_type(context, self.request.target());

        let configuration = configuration_type.const_named_struct(&[
            usize.const_int(capacity, false).into(),
            usize.const_all_ones().into(),
            context.i32_type().const_int(capabilities, false).into(),
            pointer.into(),
            pointer.into(),
            pointer.into(),
            usize.const_zero().into(),
            usize.const_zero().into(),
        ]);

        let role = RuntimeAbiRole::TestExecutionConfiguration;

        if !host.requirements().requires_role(role) {
            return Ok(configuration.into());
        }

        // The test adapter adds the native task callbacks that carry each root's
        // capture sinks and cancellation into its child tasks.
        let slot = self.allocate_temporary(configuration_type, "runtime.configuration")?;

        llvm(self.builder.build_store(slot, configuration))?;

        self.invoke_native_runtime(MirRuntimeReference::new(role, self.unit.target().runtime_abi()), &[slot.into()])?;

        llvm(self.builder.build_load(configuration_type, slot, "runtime.configuration"))
    }

    fn require_initialization(&mut self, status: IntValue<'context>) -> Result<(), CodegenFailure> {
        let initialized = llvm(self.builder.build_int_compare(
            IntPredicate::EQ,
            status,
            status.get_type().const_zero(),
            "runtime.initialized",
        ))?;

        let existing = llvm(self.builder.build_int_compare(
            IntPredicate::EQ,
            status,
            status.get_type().const_int(
                u64::from(bray_runtime_abi::NativeRuntimeStatus::ALREADY_INITIALIZED.code()),
                false,
            ),
            "runtime.already_initialized",
        ))?;

        let ready = llvm(self.builder.build_or(initialized, existing, "runtime.ready"))?;

        let context = self.types.context();
        let continuation = context.append_basic_block(self.function, "runtime.ready");
        let failure = context.append_basic_block(self.function, "runtime.initialization.failed");

        llvm(self.builder.build_conditional_branch(ready, continuation, failure))?;

        self.builder.position_at_end(failure);

        let unreported = self.unreported_status(status)?;

        self.abandon_startup(unreported)?;
        self.builder.position_at_end(continuation);

        Ok(())
    }

    /// Ends a program whose start failed, and reports the failure when nothing has reported it yet.
    pub(super) fn abandon_startup(&mut self, unreported: IntValue<'context>) -> Result<(), CodegenFailure> {
        let bray_ir::MirUnitKind::ExecutableHost(host) = self.unit.kind() else {
            unreachable!("a program start retains its executable host");
        };

        let requirements = host.requirements();
        let runtime = |role| MirRuntimeReference::new(role, self.unit.target().runtime_abi());

        let reporting = requirements
            .requires_role(RuntimeAbiRole::EntryFailureReporting)
            .then(|| runtime(RuntimeAbiRole::EntryFailureReporting));

        // No task runs yet. Retire accepted execution services before releasing
        // their common host and report backing.
        let shutdown = [
            RuntimeAbiRole::ExecutionShutdown,
            requirements.shutdown_role(),
        ]
        .into_iter()
        .filter(|role| requirements.requires_role(*role))
        .map(runtime)
        .collect::<Vec<_>>();

        if let Some(reporting) = reporting {
            self.report_unrun_entry(unreported, reporting)?;
        }

        for runtime in shutdown {
            self.invoke_native_runtime(runtime, &[])?;
        }

        self.translate_compiler_shutdown(self.types.context().i64_type().const_int(1, false))?;
        llvm(self.builder.build_unreachable())?;

        Ok(())
    }

    /// Returns whether a failed runtime status still needs a report. The boundary that returned
    /// [`bray_runtime_abi::NativeRuntimeStatus::PANICKED`] has already reported its panic.
    pub(in crate::translation::unit::effect) fn unreported_status(
        &self,
        status: IntValue<'context>,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        llvm(
            self.builder.build_int_compare(
                IntPredicate::NE,
                status,
                status
                    .get_type()
                    .const_int(u64::from(bray_runtime_abi::NativeRuntimeStatus::PANICKED.code()), false),
                "runtime.failure.unreported",
            ),
        )
    }

    /// Reports an entry that the runtime could not run when `unreported` holds.
    pub(in crate::translation::unit::effect) fn report_unrun_entry(
        &mut self,
        unreported: IntValue<'context>,
        reporting: MirRuntimeReference,
    ) -> Result<(), CodegenFailure> {
        let reason = self
            .types
            .context()
            .i32_type()
            .const_int(u64::from(NativeEntryFailure::NOT_RUN.code()), false);

        self.invoke_native_runtime_if(unreported, reporting, &[reason.into()])
    }
}
