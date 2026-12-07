use bray_ir::MirUnit;
use bray_symbols::SemanticValue;

use super::super::support::{write_bool, write_count, write_optional};
use super::unit::{Encoder, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn frame_descriptor(&mut self, unit: &MirUnit) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let Some(frame) = unit.frame_descriptor() else {
            self.wire.write_u32(0);

            return Ok(());
        };

        self.wire.write_u32(1);
        self.wire.write_bytes(&frame.frame().digest());
        self.wire.write_u16(frame.abi_version().major());
        self.wire.write_u16(frame.abi_version().minor());

        for operation in bray_runtime_interface::ProtectedFrameAbiOperation::ALL {
            let version = frame.frame_abi().operation(operation);

            self.wire.write_u16(version.major());
            self.wire.write_u16(version.minor());
        }

        self.ty(frame.result_type())?;

        match frame.completion_state() {
            Some(state) => {
                self.wire.write_u32(1);
                self.wire.write_u32(state.raw());
            }
            None => self.wire.write_u32(0),
        }

        match frame.capture_cleanup() {
            Some((quiescence, destruction)) => {
                self.wire.write_u32(1);
                self.wire.write_u32(quiescence.raw());
                self.wire.write_u32(destruction.raw());
            }
            None => self.wire.write_u32(0),
        }

        write_count(&mut self.wire, frame.states().len());

        for state in frame.states() {
            self.wire.write_u32(state.state().raw());
            self.wire.write_u32(state.entry().slot());
            self.frame_retention(state.retention());
        }

        Ok(())
    }

    pub(super) fn frame_retention(&mut self, retention: &bray_ir::MirFrameRetention) {
        self.wire.write_u32(retention.broadcast().slot());

        self.wire.write_u32(retention.affinity().code());

        self.wire.write_u32(u32::from(retention.is_completion_cleanup()));

        for requirements in retention.operation_requirements() {
            write_count(&mut self.wire, requirements.len());

            for requirement in requirements.iter() {
                self.execution_lane(*requirement);
            }
        }

        write_count(&mut self.wire, retention.initialized_storages().len());

        for storage in retention.initialized_storages() {
            self.wire.write_u32(storage.slot());
        }
    }

    fn execution_lane(&mut self, lane: bray_runtime_interface::ExecutionLaneRequirement) {
        self.wire.write_u32(match lane {
            bray_runtime_interface::ExecutionLaneRequirement::Blocking => 0,
            bray_runtime_interface::ExecutionLaneRequirement::Compute => 1,
            bray_runtime_interface::ExecutionLaneRequirement::MainThread => 2,
        });
    }

    pub(super) fn async_operation(
        &mut self,
        operation: &bray_ir::MirAsyncOperation,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        use bray_ir::MirAsyncOperation as Operation;

        match operation {
            Operation::CreateFrame { frame, initializer } => {
                self.wire.write_u32(0);
                self.frame_reference(*frame);

                match initializer {
                    bray_ir::MirFrameInitializer::Callable(call) => {
                        self.wire.write_u32(0);
                        self.call(call)?;
                    }
                    bray_ir::MirFrameInitializer::TaskObservation {
                        task,
                        result,
                        variants,
                        runtime,
                        request_cancellation,
                    } => {
                        self.wire.write_u32(1);
                        self.operand(task)?;
                        self.ty(result.completion_type())?;
                        self.ty(result.future_type())?;
                        self.run_result_variants(*variants)?;
                        self.runtime_reference(*runtime);
                        write_bool(&mut self.wire, *request_cancellation);
                    }
                }
            }
            Operation::MoveInactiveFrame { frame, source, destination } => {
                self.wire.write_u32(1);
                self.frame_reference(*frame);
                self.place(source)?;
                self.place(destination)?;
            }
            Operation::ResumeFrame { frame, state, storage, runtime } => {
                self.wire.write_u32(2);
                self.wire.write_bytes(&frame.digest());
                self.wire.write_u32(state.raw());
                self.wire.write_u32(storage.slot());
                self.runtime_reference(*runtime);
            }
            Operation::ComposeAwaitedFrame { parent, child, resume_state, frame, composition } => {
                self.wire.write_u32(3);
                self.wire.write_bytes(&parent.digest());
                self.frame_reference(*child);
                self.wire.write_u32(resume_state.raw());
                self.operand(frame)?;

                match composition {
                    bray_ir::MirFrameComposition::Completion(storage) => {
                        self.wire.write_u32(0);
                        self.wire.write_u32(storage.slot());
                    }
                    bray_ir::MirFrameComposition::Abandon => self.wire.write_u32(1),
                    bray_ir::MirFrameComposition::Quiesce => self.wire.write_u32(2),
                }
            }
            Operation::CommitAwaitedCompletion { child, completion } => {
                self.wire.write_u32(4);
                self.frame_reference(*child);

                write_optional(&mut self.wire, *completion, |wire, storage| wire.write_u32(storage.slot()));
            }
            Operation::StartTask { frame, value, allocation, start } => {
                self.wire.write_u32(5);
                self.frame_reference(*frame);
                self.operand(value)?;
                self.runtime_reference(*allocation);
                self.runtime_reference(*start);
            }
            Operation::RequestTaskCancellation { task, runtime } => {
                self.wire.write_u32(6);
                self.place(task)?;
                self.runtime_reference(*runtime);
            }
            Operation::ObserveFrameCancellation => self.wire.write_u32(14),
            Operation::ObserveCurrentRunCancellation { runtime } => {
                self.wire.write_u32(7);
                self.runtime_reference(*runtime);
            }
            Operation::ResolveTask { task, variants, runtime } => {
                self.wire.write_u32(8);
                self.place(task)?;
                self.run_result_variants(*variants)?;
                self.runtime_reference(*runtime);
            }
            Operation::PublishTerminalState { state, runtime } => {
                self.wire.write_u32(9);

                match state {
                    bray_ir::MirTaskTerminalState::Completed { value, report } => {
                        self.wire.write_u32(0);
                        self.operand(value)?;
                        self.optional_operand(report.as_ref())?;
                    }
                    bray_ir::MirTaskTerminalState::Cancelled(report) => {
                        self.wire.write_u32(1);
                        self.operand(report)?;
                    }
                    bray_ir::MirTaskTerminalState::Panicked(report) => {
                        self.wire.write_u32(2);
                        self.operand(report)?;
                    }
                }

                self.runtime_reference(*runtime);
            }
            Operation::BroadcastInactiveFrame { frame, runtime } => {
                self.wire.write_u32(10);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::ResolveInactiveFrame { frame, runtime } => {
                self.wire.write_u32(15);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::QuiesceInactiveFrame { frame, runtime } => {
                self.wire.write_u32(16);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::DestroyInactiveFrame { frame, runtime } => {
                self.wire.write_u32(11);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::TransferCleanupIncident { incident, report, producer, invocation, runtime } => {
                self.wire.write_u32(12);
                self.place(incident)?;
                self.place(report)?;
                self.callable_instance(producer.instance())?;
                producer.abi().visit(self)?;
                self.call_result(*invocation)?;
                self.runtime_reference(*runtime);
            }
            Operation::DestroyTerminalTask { task } => {
                self.wire.write_u32(13);
                self.operand(task)?;
            }
        }

        Ok(())
    }

    fn run_result_variants(
        &mut self,
        variants: bray_ir::MirRunResultVariants,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.symbol(variants.completed().into())?;
        self.symbol(variants.panicked().into())?;

        self.symbol(variants.cancelled().into())
    }

    fn frame_reference(&mut self, reference: bray_ir::MirFrameReference) {
        match reference {
            bray_ir::MirFrameReference::Known(frame) => {
                self.wire.write_u32(0);
                self.wire.write_bytes(&frame.digest());
            }
            bray_ir::MirFrameReference::Erased => self.wire.write_u32(1),
        }
    }
}
