use std::collections::BTreeSet;

use bray_bound_tree::BoundFutureConstruction;
use bray_ir::{MirCallableReference, MirFrameDescriptor, MirFrameReference, MirFrameState, MirStorageId};
use bray_runtime_interface::{ExecutionLaneRequirement, ProtectedFrameAbiOperation, ProtectedFrameAbiVersions};
use bray_symbols::SemanticDecoder;

use crate::{ExecutableTemplateField, InterfaceMalformedCause, InterfaceSymbolResolver};

use super::super::support::{malformed, read_bool, read_optional, read_u32, slot_index, unknown_tag};
use super::unit::{Decoder, ExecutableTemplateDecodeError};

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn frame_retention(&mut self) -> Result<bray_ir::MirFrameRetention, ExecutableTemplateDecodeError> {
        let broadcast = self.block_id()?;

        let raw_affinity = read_u32(&mut self.reader, ExecutableTemplateField::FrameAffinity)?;

        let affinity = bray_runtime_interface::ProtectedFrameAffinity::from_code(raw_affinity).ok_or_else(|| {
            unknown_tag::<ExecutableTemplateDecodeError>(ExecutableTemplateField::FrameAffinity, raw_affinity)
        })?;

        let completion_cleanup = read_bool(&mut self.reader, ExecutableTemplateField::FrameCompletionCleanup)?;

        let mut requirements = [Vec::new(), Vec::new(), Vec::new()];

        for lanes in &mut requirements {
            let lane_count = self.count(ExecutableTemplateField::ExecutionLaneCount)?;

            *lanes = self.items(lane_count)?;

            for _ in 0..lane_count {
                lanes.push(self.execution_lane()?);
            }
        }

        let storage_count = self.count(ExecutableTemplateField::FrameRetentionStorageCount)?;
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

        let field = ExecutableTemplateField::AsyncOperation;

        match read_u32(&mut self.reader, field)? {
            0 => {
                let frame = self.frame_reference()?;

                let field = ExecutableTemplateField::FrameInitializer;

                let initializer = match read_u32(&mut self.reader, field)? {
                    0 => bray_ir::MirFrameInitializer::Callable(self.call()?),
                    1 => bray_ir::MirFrameInitializer::TaskObservation {
                        task: self.operand()?,
                        result: BoundFutureConstruction::new(self.ty()?, self.ty()?),
                        variants: self.run_result_variants()?,
                        runtime: self.runtime_reference()?,
                        request_cancellation: read_bool(
                            &mut self.reader,
                            ExecutableTemplateField::RequestCancellation,
                        )?,
                    },
                    other => return Err(unknown_tag(field, other)),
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
                state: bray_ir::MirFrameStateId::new(read_u32(&mut self.reader, ExecutableTemplateField::FrameState)?),
                storage: self.storage_id()?,
                runtime: self.runtime_reference()?,
            }),
            3 => Ok(Operation::ComposeAwaitedFrame {
                parent: self.frame_id()?,
                child: self.frame_reference()?,
                resume_state: bray_ir::MirFrameStateId::new(read_u32(
                    &mut self.reader,
                    ExecutableTemplateField::FrameState,
                )?),
                frame: self.operand()?,
                composition: match read_u32(&mut self.reader, ExecutableTemplateField::FrameComposition)? {
                    0 => bray_ir::MirFrameComposition::Completion(self.storage_id()?),
                    1 => bray_ir::MirFrameComposition::Abandon,
                    2 => bray_ir::MirFrameComposition::Quiesce,
                    other => return Err(unknown_tag(ExecutableTemplateField::FrameComposition, other)),
                },
            }),
            4 => Ok(Operation::CommitAwaitedCompletion {
                child: self.frame_reference()?,
                completion: read_optional(&mut self.reader, ExecutableTemplateField::AwaitedCompletion, |reader| {
                    read_u32(reader, ExecutableTemplateField::AwaitedCompletion)
                })?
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
                let field = ExecutableTemplateField::TaskTerminalState;

                let state = match read_u32(&mut self.reader, field)? {
                    0 => bray_ir::MirTaskTerminalState::Completed {
                        value: self.operand()?,
                        report: self.optional_operand()?,
                    },
                    1 => bray_ir::MirTaskTerminalState::Cancelled(self.operand()?),
                    2 => bray_ir::MirTaskTerminalState::Panicked(self.operand()?),
                    other => return Err(unknown_tag(field, other)),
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
            other => Err(unknown_tag(field, other)),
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
        let field = ExecutableTemplateField::FrameReference;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirFrameReference::Known(self.frame_id()?)),
            1 => Ok(MirFrameReference::Erased),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn execution_lane(&mut self) -> Result<ExecutionLaneRequirement, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::ExecutionLane;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(ExecutionLaneRequirement::Blocking),
            1 => Ok(ExecutionLaneRequirement::Compute),
            2 => Ok(ExecutionLaneRequirement::MainThread),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn frame_descriptor(&mut self) -> Result<Option<MirFrameDescriptor>, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::FrameDescriptor;

        match read_u32(&mut self.reader, field)? {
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

                let completion_state = match read_u32(&mut self.reader, ExecutableTemplateField::FrameCompletionState)?
                {
                    0 => None,
                    1 => Some(bray_ir::MirFrameStateId::new(read_u32(
                        &mut self.reader,
                        ExecutableTemplateField::FrameCompletionState,
                    )?)),
                    other => return Err(unknown_tag(ExecutableTemplateField::FrameCompletionState, other)),
                };

                let field = ExecutableTemplateField::FrameCaptureCleanup;

                let capture_cleanup = match read_u32(&mut self.reader, field)? {
                    0 => None,
                    1 => Some((
                        bray_ir::MirFrameStateId::new(read_u32(
                            &mut self.reader,
                            ExecutableTemplateField::FrameCaptureCleanup,
                        )?),
                        bray_ir::MirFrameStateId::new(read_u32(
                            &mut self.reader,
                            ExecutableTemplateField::FrameCaptureCleanup,
                        )?),
                    )),
                    other => return Err(unknown_tag(field, other)),
                };

                let state_count = self.count(ExecutableTemplateField::FrameStateCount)?;
                let mut states = self.items(state_count)?;

                for _ in 0..state_count {
                    let state =
                        bray_ir::MirFrameStateId::new(read_u32(&mut self.reader, ExecutableTemplateField::FrameState)?);

                    let entry = self.block_id()?;

                    states.push(MirFrameState::new(state, entry, self.frame_retention()?));
                }

                validate_frame_states(&states, completion_state, capture_cleanup)?;

                let descriptor =
                    MirFrameDescriptor::new(frame, abi_version, frame_abi, result_type, completion_state, states)
                        .expect("read_count bounds the frame state count to u32, so every state fits its MIR identity");

                Ok(Some(descriptor.with_capture_cleanup(capture_cleanup)))
            }
            other => Err(unknown_tag(field, other)),
        }
    }
}

/// Checks that frame states are numbered by position, enter distinct blocks, and contain every referenced state.
fn validate_frame_states(
    states: &[MirFrameState],
    completion_state: Option<bray_ir::MirFrameStateId>,
    capture_cleanup: Option<(bray_ir::MirFrameStateId, bray_ir::MirFrameStateId)>,
) -> Result<(), ExecutableTemplateDecodeError> {
    if states.is_empty() {
        return Err(malformed(InterfaceMalformedCause::Missing {
            field: ExecutableTemplateField::FrameState.into(),
        }));
    }

    let mut entries = BTreeSet::new();

    for (ordinal, state) in (0_u32..).zip(states) {
        if state.state().raw() != ordinal {
            return Err(malformed(InterfaceMalformedCause::ValueMismatch {
                field: ExecutableTemplateField::FrameState.into(),
                expected: u64::from(ordinal),
                actual: u64::from(state.state().raw()),
            }));
        }

        if !entries.insert(state.entry()) {
            return Err(malformed(InterfaceMalformedCause::Duplicate {
                field: ExecutableTemplateField::FrameStateEntry.into(),
                index: u64::from(state.entry().slot()),
            }));
        }
    }

    if let Some(completion) = completion_state {
        require_frame_state(states, ExecutableTemplateField::FrameCompletionState, completion)?;
    }

    if let Some((quiescence, destruction)) = capture_cleanup {
        require_frame_state(states, ExecutableTemplateField::FrameCaptureCleanup, quiescence)?;
        require_frame_state(states, ExecutableTemplateField::FrameCaptureCleanup, destruction)?;

        if quiescence == destruction {
            return Err(malformed(InterfaceMalformedCause::Duplicate {
                field: ExecutableTemplateField::FrameCaptureCleanup.into(),
                index: u64::from(quiescence.raw()),
            }));
        }
    }

    Ok(())
}

// States are numbered by position, so a referenced state exists exactly when it is below the state count.
fn require_frame_state(
    states: &[MirFrameState],
    field: ExecutableTemplateField,
    state: bray_ir::MirFrameStateId,
) -> Result<(), ExecutableTemplateDecodeError> {
    if slot_index(state.raw()) >= states.len() {
        return Err(malformed(InterfaceMalformedCause::InvalidReference {
            field: field.into(),
            index: u64::from(state.raw()),
            available: states.len() as u64,
        }));
    }

    Ok(())
}
