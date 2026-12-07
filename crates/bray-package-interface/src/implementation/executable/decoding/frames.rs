use std::collections::BTreeSet;

use bray_bound_tree::BoundFutureConstruction;
use bray_ir::{MirCallableReference, MirFrameDescriptor, MirFrameReference, MirFrameState, MirStorageId};
use bray_runtime_interface::{ExecutionLaneRequirement, ProtectedFrameAbiOperation, ProtectedFrameAbiVersions};
use bray_symbols::SemanticDecoder;

use crate::InterfaceSymbolResolver;

use super::super::support::{read_bool, read_optional, read_u32};
use super::unit::{Decoder, ExecutableTemplateDecodeError};

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn frame_retention(&mut self) -> Result<bray_ir::MirFrameRetention, ExecutableTemplateDecodeError> {
        let broadcast = self.block_id()?;

        let affinity = bray_runtime_interface::ProtectedFrameAffinity::from_code(read_u32(&mut self.reader)?)
            .ok_or(ExecutableTemplateDecodeError::Malformed)?;

        let completion_cleanup = match read_u32(&mut self.reader)? {
            0 => false,
            1 => true,
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        let mut requirements = [Vec::new(), Vec::new(), Vec::new()];

        for lanes in &mut requirements {
            let lane_count = self.count()?;

            *lanes = self.items(lane_count)?;

            for _ in 0..lane_count {
                lanes.push(self.execution_lane()?);
            }
        }

        let storage_count = self.count()?;
        let mut storages = self.items(storage_count)?;

        for _ in 0..storage_count {
            storages.push(self.storage_id()?);
        }

        Ok(bray_ir::MirFrameRetention::new(broadcast, [], storages)
            .with_operation_requirements(requirements)
            .with_affinity(affinity)
            .with_completion_cleanup(completion_cleanup))
    }

    pub(super) fn async_operation(&mut self) -> Result<bray_ir::MirAsyncOperation, ExecutableTemplateDecodeError> {
        use bray_ir::MirAsyncOperation as Operation;

        match read_u32(&mut self.reader)? {
            0 => {
                let frame = self.frame_reference()?;

                let initializer = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirFrameInitializer::Callable(self.call()?),
                    1 => bray_ir::MirFrameInitializer::TaskObservation {
                        task: self.operand()?,
                        result: BoundFutureConstruction::new(self.ty()?, self.ty()?),
                        variants: self.run_result_variants()?,
                        runtime: self.runtime_reference()?,
                        request_cancellation: read_bool(&mut self.reader)?,
                    },
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                Ok(Operation::CreateFrame { frame, initializer })
            }
            1 => Ok(Operation::MoveInactiveFrame {
                frame: self.frame_reference()?,
                source: self.place()?,
                destination: self.place()?,
            }),
            2 => Ok(Operation::ResumeFrame {
                frame: self.frame_id()?,
                state: bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                storage: self.storage_id()?,
                runtime: self.runtime_reference()?,
            }),
            3 => Ok(Operation::ComposeAwaitedFrame {
                parent: self.frame_id()?,
                child: self.frame_reference()?,
                resume_state: bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                frame: self.operand()?,
                composition: match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirFrameComposition::Completion(self.storage_id()?),
                    1 => bray_ir::MirFrameComposition::Abandon,
                    2 => bray_ir::MirFrameComposition::Quiesce,
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                },
            }),
            4 => Ok(Operation::CommitAwaitedCompletion {
                child: self.frame_reference()?,
                completion: read_optional(&mut self.reader, read_u32)?
                    .map(|slot| MirStorageId::from_slot(self.unit, slot)),
            }),
            5 => Ok(Operation::StartTask {
                frame: self.frame_reference()?,
                value: self.operand()?,
                allocation: self.runtime_reference()?,
                start: self.runtime_reference()?,
            }),
            6 => Ok(Operation::RequestTaskCancellation {
                task: self.place()?,
                runtime: self.runtime_reference()?,
            }),
            7 => Ok(Operation::ObserveCurrentRunCancellation { runtime: self.runtime_reference()? }),
            8 => Ok(Operation::ResolveTask {
                task: self.place()?,
                variants: self.run_result_variants()?,
                runtime: self.runtime_reference()?,
            }),
            9 => {
                let state = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirTaskTerminalState::Completed {
                        value: self.operand()?,
                        report: self.optional_operand()?,
                    },
                    1 => bray_ir::MirTaskTerminalState::Cancelled(self.operand()?),
                    2 => bray_ir::MirTaskTerminalState::Panicked(self.operand()?),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                Ok(Operation::PublishTerminalState { state, runtime: self.runtime_reference()? })
            }
            10 => Ok(Operation::BroadcastInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            11 => Ok(Operation::DestroyInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            12 => Ok(Operation::TransferCleanupIncident {
                incident: self.place()?,
                report: self.place()?,
                producer: MirCallableReference::new(self.callable_instance()?, self.value()?),
                invocation: self.call_result()?,
                runtime: self.runtime_reference()?,
            }),
            13 => Ok(Operation::DestroyTerminalTask { task: self.operand()? }),
            14 => Ok(Operation::ObserveFrameCancellation),
            15 => Ok(Operation::ResolveInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            16 => Ok(Operation::QuiesceInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn run_result_variants(&mut self) -> Result<bray_ir::MirRunResultVariants, ExecutableTemplateDecodeError> {
        Ok(bray_ir::MirRunResultVariants::new(
            self.exact_symbol()?,
            self.exact_symbol()?,
            self.exact_symbol()?,
        ))
    }

    fn frame_reference(&mut self) -> Result<MirFrameReference, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirFrameReference::Known(self.frame_id()?)),
            1 => Ok(MirFrameReference::Erased),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn execution_lane(&mut self) -> Result<ExecutionLaneRequirement, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(ExecutionLaneRequirement::Blocking),
            1 => Ok(ExecutionLaneRequirement::Compute),
            2 => Ok(ExecutionLaneRequirement::MainThread),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    pub(super) fn frame_descriptor(&mut self) -> Result<Option<MirFrameDescriptor>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(None),
            1 => {
                let frame = self.frame_id()?;
                let abi_version = self.runtime_version()?;
                let mut versions = Vec::with_capacity(ProtectedFrameAbiOperation::ALL.len());

                for _ in ProtectedFrameAbiOperation::ALL {
                    versions.push(self.runtime_version()?);
                }

                let frame_abi =
                    ProtectedFrameAbiVersions::new(versions[0], versions[1], versions[2], versions[3], versions[4]);

                let result_type = self.ty()?;

                let completion_state = match read_u32(&mut self.reader)? {
                    0 => None,
                    1 => Some(bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?)),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                let capture_cleanup = match read_u32(&mut self.reader)? {
                    0 => None,
                    1 => Some((
                        bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                        bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                    )),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                let state_count = self.count()?;
                let mut states = self.items(state_count)?;

                for _ in 0..state_count {
                    let state = bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?);
                    let entry = self.block_id()?;

                    states.push(MirFrameState::new(state, entry, self.frame_retention()?));
                }

                let mut entries = BTreeSet::new();

                if states.is_empty()
                    || capture_cleanup.is_some_and(|(quiescence, destruction)| {
                        quiescence == destruction
                            || [quiescence, destruction]
                                .into_iter()
                                .any(|entry| !states.iter().any(|state| state.state() == entry))
                    })
                    || completion_state
                        .is_some_and(|completion| !states.iter().any(|state| state.state() == completion))
                    || states
                        .iter()
                        .enumerate()
                        .any(|(ordinal, state)| u32::try_from(ordinal).ok() != Some(state.state().raw()))
                    || states.iter().any(|state| !entries.insert(state.entry()))
                {
                    return Err(ExecutableTemplateDecodeError::Malformed);
                }

                MirFrameDescriptor::new(frame, abi_version, frame_abi, result_type, completion_state, states)
                    .map(|descriptor| Some(descriptor.with_capture_cleanup(capture_cleanup)))
                    .map_err(|_| ExecutableTemplateDecodeError::Malformed)
            }
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }
}
