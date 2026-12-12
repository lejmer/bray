use bray_ir::{
    MirCleanupEdge, MirCleanupPhase, MirEdge, MirPatternPredicate, MirSwitchCase, MirTerminatorKind, MirUnit,
};

use super::super::support::{write_bool, write_count};
use super::unit::{Encoder, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn terminator(
        &mut self,
        terminator: &MirTerminatorKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match terminator {
            MirTerminatorKind::Goto(edge) => {
                self.wire.write_u32(0);
                self.edge(edge)?;
            }
            MirTerminatorKind::Branch { condition, then_edge, else_edge } => {
                self.wire.write_u32(1);
                self.operand(condition)?;
                self.edge(then_edge)?;
                self.edge(else_edge)?;
            }
            MirTerminatorKind::PatternBranch { subject, predicate, matched, unmatched } => {
                self.wire.write_u32(2);
                self.operand(subject)?;
                self.pattern_predicate(*predicate)?;
                self.edge(matched)?;
                self.edge(unmatched)?;
            }
            MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
                self.wire.write_u32(4);
                self.operand(discriminant)?;
                write_count(&mut self.wire, cases.len());

                for case in cases.iter() {
                    self.switch_case(case)?;
                }

                self.edge(otherwise)?;
            }
            MirTerminatorKind::Return { value, report } => {
                self.wire.write_u32(5);
                self.optional_operand(value.as_ref())?;
                self.optional_operand(report.as_ref())?;
            }
            MirTerminatorKind::Unreachable => self.wire.write_u32(6),
            MirTerminatorKind::Suspend {
                kind,
                payload,
                resume_state,
                resume,
                cancellation,
                registration,
                wake,
            } => {
                self.wire.write_u32(7);

                self.wire.write_u32(match kind {
                    bray_ir::MirSuspensionKind::Awaited => 0,
                    bray_ir::MirSuspensionKind::Yield => 1,
                    bray_ir::MirSuspensionKind::TaskEvent => 2,
                });

                self.optional_operand(payload.as_ref())?;
                self.wire.write_u32(resume_state.raw());
                self.edge(resume)?;
                self.cleanup_edge(cancellation)?;
                self.runtime_reference(*registration);
                self.runtime_reference(*wake);
            }
            MirTerminatorKind::ForwardRunResult { result, edges } => {
                self.wire.write_u32(8);
                self.operand(result)?;
                self.symbol(edges.completed_variant().into())?;
                self.edge(edges.completed())?;
                self.symbol(edges.panicked_variant().into())?;
                self.cleanup_edge(edges.panicked())?;
                self.symbol(edges.cancelled_variant().into())?;
                self.cleanup_edge(edges.cancelled())?;
            }
            MirTerminatorKind::BeginCleanup(edge) => {
                self.wire.write_u32(9);
                self.cleanup_edge(edge)?;
            }
            MirTerminatorKind::ContinueCleanup(edge) => {
                self.wire.write_u32(10);
                self.cleanup_edge(edge)?;
            }
            MirTerminatorKind::Panic { report, cleanup } => {
                self.wire.write_u32(11);
                self.operand(report)?;
                self.cleanup_edge(cleanup)?;
            }
            MirTerminatorKind::PropagatePanic { report, runtime } => {
                self.wire.write_u32(12);
                self.operand(report)?;
                self.runtime_reference(*runtime);
            }
            MirTerminatorKind::PropagateCancellation { report, runtime } => {
                self.wire.write_u32(13);
                self.operand(report)?;
                self.runtime_reference(*runtime);
            }
            MirTerminatorKind::CancelCurrentRun { cleanup } => {
                self.wire.write_u32(14);
                self.cleanup_edge(cleanup)?;
            }
            MirTerminatorKind::InlineAssembly(assembly) => {
                self.wire.write_u32(15);
                self.inline_assembly_contract(assembly.contract())?;
                self.operand(assembly.inputs())?;
                self.ty(assembly.inputs_type())?;
                self.ty(assembly.output_type())?;
                self.wire.write_u32(assembly.normal().slot());
                write_count(&mut self.wire, assembly.alternates().len());

                for alternate in assembly.alternates() {
                    self.wire.write_u32(alternate.slot());
                }

                self.callable_references(assembly.symbols())?;
            }
            MirTerminatorKind::RangeIterate { cursor, element_type, item, exhausted } => {
                self.wire.write_u32(16);
                self.place(cursor)?;
                self.ty(*element_type)?;
                self.wire.write_u32(item.slot());
                self.edge(exhausted)?;
            }
            MirTerminatorKind::TakeCallReport { completed, report } => {
                self.wire.write_u32(18);
                self.edge(completed)?;
                self.place(report)?;
            }
            MirTerminatorKind::CheckCallOutcome {
                completed,
                panicked,
                cancelled,
                completed_report,
                returned_input,
            } => {
                self.wire.write_u32(17);
                self.edge(completed)?;

                for failure in [panicked, cancelled] {
                    self.wire.write_u32(failure.target().slot());
                    self.place(failure.report())?;
                }

                write_bool(&mut self.wire, completed_report.is_some());

                if let Some(report) = completed_report {
                    self.place(report)?;
                }

                write_bool(&mut self.wire, returned_input.is_some());

                if let Some(storage) = returned_input {
                    self.wire.write_u32(storage.slot());
                }
            }
        }

        Ok(())
    }

    fn edge(&mut self, edge: &MirEdge) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(edge.target().slot());

        self.operands(edge.arguments())
    }

    fn cleanup_edge(&mut self, edge: &MirCleanupEdge) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.cleanup_phase(edge.phase());

        self.edge(edge.edge())
    }

    fn switch_case(&mut self, case: &MirSwitchCase) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.constant_value(case.value())?;

        self.edge(case.edge())
    }

    pub(super) fn cleanup_continuation(
        &mut self,
        unit: &MirUnit,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let Some(continuation) = unit.cleanup_continuation() else {
            self.wire.write_u32(0);

            return Ok(());
        };

        self.wire.write_u32(1);
        self.wire.write_u32(continuation.receiver().slot());

        self.place(
            continuation
                .selector()
                .expect("lowering lays out the owner's record of every destructor"),
        )?;

        write_count(&mut self.wire, continuation.entries().len());

        for entry in continuation.entries() {
            self.wire.write_u32(entry.handoff().slot());
            self.wire.write_u32(entry.tail().slot());
        }

        Ok(())
    }

    pub(super) fn cleanup_phase(&mut self, phase: MirCleanupPhase) {
        self.wire.write_u32(match phase {
            MirCleanupPhase::TaskCancellation => 0,
            MirCleanupPhase::LifecycleResolution => 1,
        });
    }

    fn pattern_predicate(
        &mut self,
        predicate: MirPatternPredicate,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match predicate {
            MirPatternPredicate::Literal(value) => {
                self.wire.write_u32(0);
                self.constant_value(value)?;
            }
            MirPatternPredicate::Constant(term) => {
                self.wire.write_u32(1);
                self.constant_term(term)?;
            }
            MirPatternPredicate::NullableAbsent => self.wire.write_u32(2),
            MirPatternPredicate::NullablePresent => self.wire.write_u32(3),
            MirPatternPredicate::ActiveUnionVariant(variant) => {
                self.wire.write_u32(4);
                self.symbol(variant.into())?;
            }
            MirPatternPredicate::ProductShape(product) => {
                self.wire.write_u32(5);
                self.symbol(product.into())?;
            }
            MirPatternPredicate::TupleShape(arity) => {
                self.wire.write_u32(6);
                self.wire.write_u32(arity);
            }
            MirPatternPredicate::ArrayShape(length) => {
                self.wire.write_u32(7);
                self.wire.write_u32(length);
            }
            MirPatternPredicate::OwnedTarget => self.wire.write_u32(8),
        }

        Ok(())
    }
}
