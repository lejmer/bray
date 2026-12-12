use bray_ir::{MirCleanupEdge, MirCleanupPhase, MirEdge, MirPatternPredicate, MirSwitchCase, MirTerminatorKind};

use crate::{ExecutableTemplateField, InterfaceSymbolResolver};

use super::super::support::{read_bool, read_u32, unknown_tag};
use super::unit::{Decoder, ExecutableTemplateDecodeError};

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn terminator(&mut self) -> Result<MirTerminatorKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::Terminator;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirTerminatorKind::Goto(self.edge()?)),
            1 => Ok(MirTerminatorKind::Branch {
                condition: self.operand()?,
                then_edge: self.edge()?,
                else_edge: self.edge()?,
            }),
            2 => Ok(MirTerminatorKind::PatternBranch {
                subject: self.operand()?,
                predicate: self.pattern_predicate()?,
                matched: self.edge()?,
                unmatched: self.edge()?,
            }),
            4 => {
                let discriminant = self.operand()?;
                let count = self.count(ExecutableTemplateField::SwitchCaseCount)?;
                let mut cases = self.items(count)?;

                for _ in 0..count {
                    cases.push(MirSwitchCase::new(self.constant_value()?, self.edge()?));
                }

                Ok(MirTerminatorKind::Switch {
                    discriminant,
                    cases: cases.into(),
                    otherwise: self.edge()?,
                })
            }
            5 => Ok(MirTerminatorKind::Return {
                value: self.optional_operand()?,
                report: self.optional_operand()?,
            }),
            6 => Ok(MirTerminatorKind::Unreachable),
            7 => {
                let field = ExecutableTemplateField::SuspensionKind;

                let kind = match read_u32(&mut self.reader, field)? {
                    0 => bray_ir::MirSuspensionKind::Awaited,
                    1 => bray_ir::MirSuspensionKind::Yield,
                    2 => bray_ir::MirSuspensionKind::TaskEvent,
                    other => return Err(unknown_tag(field, other)),
                };

                Ok(MirTerminatorKind::Suspend {
                    kind,
                    payload: self.optional_operand()?,
                    resume_state: bray_ir::MirFrameStateId::new(read_u32(
                        &mut self.reader,
                        ExecutableTemplateField::FrameState,
                    )?),
                    resume: self.edge()?,
                    cancellation: self.cleanup_edge()?,
                    registration: self.runtime_reference()?,
                    wake: self.runtime_reference()?,
                })
            }
            8 => {
                let result = self.operand()?;
                let completed = (self.exact_symbol()?, self.edge()?);
                let panicked = (self.exact_symbol()?, self.cleanup_edge()?);
                let cancelled = (self.exact_symbol()?, self.cleanup_edge()?);

                Ok(MirTerminatorKind::ForwardRunResult {
                    result,
                    edges: bray_ir::MirRunResultEdges::new(completed, panicked, cancelled),
                })
            }
            9 => Ok(MirTerminatorKind::BeginCleanup(self.cleanup_edge()?)),
            10 => Ok(MirTerminatorKind::ContinueCleanup(self.cleanup_edge()?)),
            11 => Ok(MirTerminatorKind::Panic {
                report: self.operand()?,
                cleanup: self.cleanup_edge()?,
            }),
            12 => Ok(MirTerminatorKind::PropagatePanic {
                report: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            13 => Ok(MirTerminatorKind::PropagateCancellation {
                report: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            14 => Ok(MirTerminatorKind::CancelCurrentRun { cleanup: self.cleanup_edge()? }),
            15 => {
                let contract = self.inline_assembly_contract(true)?;
                let inputs = self.operand()?;
                let inputs_type = self.ty()?;
                let output_type = self.ty()?;

                self.validate_inline_assembly_value_types(inputs_type, Some(output_type), contract)?;

                let normal = self.block_id()?;
                let alternate_count = self.count(ExecutableTemplateField::BranchAlternateCount)?;
                let mut alternates = self.items(alternate_count)?;

                for _ in 0..alternate_count {
                    alternates.push(self.block_id()?);
                }

                Ok(MirTerminatorKind::InlineAssembly(Box::new(
                    bray_ir::MirInlineAssemblyTerminator::new(
                        contract,
                        inputs,
                        inputs_type,
                        output_type,
                        normal,
                        alternates,
                        self.callable_references()?,
                    ),
                )))
            }
            16 => Ok(MirTerminatorKind::RangeIterate {
                cursor: self.place()?,
                element_type: self.ty()?,
                item: self.block_id()?,
                exhausted: self.edge()?,
            }),
            18 => Ok(MirTerminatorKind::TakeCallReport { completed: self.edge()?, report: self.place()? }),
            17 => Ok(MirTerminatorKind::CheckCallOutcome {
                completed: self.edge()?,
                panicked: bray_ir::MirCallFailureEdge::new(self.block_id()?, self.place()?),
                cancelled: bray_ir::MirCallFailureEdge::new(self.block_id()?, self.place()?),
                completed_report: if read_bool(&mut self.reader, ExecutableTemplateField::CompletedReport)? {
                    Some(self.place()?)
                } else {
                    None
                },
                returned_input: read_bool(&mut self.reader, ExecutableTemplateField::ReturnedInput)?
                    .then(|| self.storage_id())
                    .transpose()?,
            }),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn edge(&mut self) -> Result<MirEdge, ExecutableTemplateDecodeError> {
        Ok(MirEdge::new(self.block_id()?, self.operands()?))
    }

    fn cleanup_edge(&mut self) -> Result<MirCleanupEdge, ExecutableTemplateDecodeError> {
        Ok(MirCleanupEdge::new(self.cleanup_phase()?, self.edge()?))
    }

    pub(super) fn cleanup_phase(&mut self) -> Result<MirCleanupPhase, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::CleanupPhase;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirCleanupPhase::TaskCancellation),
            1 => Ok(MirCleanupPhase::LifecycleResolution),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn pattern_predicate(&mut self) -> Result<MirPatternPredicate, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::PatternPredicate;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirPatternPredicate::Literal(self.constant_value()?)),
            1 => Ok(MirPatternPredicate::Constant(self.constant_term()?)),
            2 => Ok(MirPatternPredicate::NullableAbsent),
            3 => Ok(MirPatternPredicate::NullablePresent),
            4 => Ok(MirPatternPredicate::ActiveUnionVariant(self.exact_symbol()?)),
            5 => Ok(MirPatternPredicate::ProductShape(self.exact_symbol()?)),
            6 => Ok(MirPatternPredicate::TupleShape(read_u32(
                &mut self.reader,
                ExecutableTemplateField::PatternShape,
            )?)),
            7 => Ok(MirPatternPredicate::ArrayShape(read_u32(
                &mut self.reader,
                ExecutableTemplateField::PatternShape,
            )?)),
            8 => Ok(MirPatternPredicate::OwnedTarget),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn cleanup_continuation(
        &mut self,
    ) -> Result<Option<bray_ir::MirCleanupContinuation>, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::CleanupContinuation;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(None),
            1 => {
                let context = self.storage_id()?;
                let selector = self.place()?;
                let count = self.count(ExecutableTemplateField::CleanupEntryCount)?;
                let mut entries = self.items(count)?;

                for _ in 0..count {
                    let handoff = self.block_id()?;
                    let ordinary = self.block_id()?;
                    let abandoned = self.block_id()?;

                    let initial = read_bool(&mut self.reader, ExecutableTemplateField::CleanupInitialState)?;

                    entries.push(bray_ir::MirCleanupEntry::new(handoff, ordinary, abandoned, initial));
                }

                Ok(Some(bray_ir::MirCleanupContinuation::new(context, selector, entries)))
            }
            other => Err(unknown_tag(field, other)),
        }
    }
}
