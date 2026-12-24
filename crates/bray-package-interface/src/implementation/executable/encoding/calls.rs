use bray_bound_tree::BoundCallResult;
use bray_ir::{MirCall, MirCallArgument, MirCallTarget};
use bray_symbols::{CallablePhaseBehaviors, SemanticValue};

use super::super::support::{write_bool, write_count};
use super::unit::{Encoder, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn outgoing_owner(
        &mut self,
        owner: &bray_ir::MirOutgoingOwner,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match owner {
            bray_ir::MirOutgoingOwner::FrameFactory(callee) => {
                self.wire.write_u32(2);
                self.operand(callee)?;
            }
            bray_ir::MirOutgoingOwner::Value(ty) => {
                self.wire.write_u32(0);
                self.ty(*ty)?;
            }
            bray_ir::MirOutgoingOwner::Invocation { selection, result } => {
                self.wire.write_u32(1);
                self.callable_selection(selection)?;
                self.call_result(*result)?;
            }
            bray_ir::MirOutgoingOwner::Contents(ty) => {
                self.wire.write_u32(3);
                self.ty(*ty)?;
            }
            bray_ir::MirOutgoingOwner::Held(value) => {
                self.wire.write_u32(4);
                self.operand(value)?;
            }
            bray_ir::MirOutgoingOwner::Unused(value) => {
                self.wire.write_u32(5);
                self.operand(value)?;
            }
        }

        Ok(())
    }

    pub(super) fn call(&mut self, call: &MirCall) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        write_bool(&mut self.wire, call.is_cleanup());
        write_bool(&mut self.wire, call.takes_present_completion());

        call.invocation().visit(self)?;

        match call.target() {
            MirCallTarget::Lifecycle { role, ty } => {
                self.wire.write_u32(5);

                self.wire.write_u32(match role {
                    bray_ir::MirGeneratedLifecycleRole::Quiesce => 0,
                    bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer => 2,
                    bray_ir::MirGeneratedLifecycleRole::Destroy(bray_ir::MirDestructionDisposition::Dynamic) => 1,
                    bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution) => 3,
                    role => panic!("validated MIR has no cleanup frame for {role:?}"),
                });

                self.ty(*ty)?;
            }
            MirCallTarget::Direct(reference) => {
                self.wire.write_u32(0);
                self.callable_instance(reference.instance())?;
                reference.abi().visit(self)?;
            }
            MirCallTarget::Indirect { callee, abi } => {
                self.wire.write_u32(1);
                self.operand(callee)?;
                abi.visit(self)?;
            }
            MirCallTarget::Runtime(reference) => {
                self.wire.write_u32(2);
                self.runtime_reference(*reference);
            }
            MirCallTarget::Predicate(reference) => {
                self.wire.write_u32(4);

                match reference {
                    bray_ir::MirPredicateReference::Clause { callable, ordinal } => {
                        self.wire.write_u32(0);
                        self.callable_instance(callable.instance())?;
                        callable.abi().visit(self)?;
                        self.wire.write_u32(ordinal.raw());
                    }
                    bray_ir::MirPredicateReference::Predicate(predicate) => {
                        self.wire.write_u32(1);
                        self.symbol(predicate.definition().into_any())?;
                        self.substitution(predicate.substitution())?;

                        match predicate.requirement() {
                            Some(requirement) => {
                                self.wire.write_u32(1);
                                self.implementation_requirement(requirement)?;
                            }
                            None => self.wire.write_u32(0),
                        }
                    }
                    bray_ir::MirPredicateReference::Condition { condition, input_types } => {
                        self.wire.write_u32(2);
                        self.constant_term(*condition)?;
                        write_count(&mut self.wire, input_types.len());

                        for ty in input_types.iter() {
                            self.ty(*ty)?;
                        }
                    }
                }
            }
            MirCallTarget::DefaultValue { owner, provider } => {
                self.wire.write_u32(3);

                match owner {
                    bray_ir::MirDefaultOwner::Callable(callable) => {
                        self.wire.write_u32(0);
                        self.callable_selection(callable)?;
                    }
                    bray_ir::MirDefaultOwner::Type { target, ty } => {
                        self.wire.write_u32(1);
                        self.construction_target(*target)?;
                        self.ty(*ty)?;
                    }
                }

                self.symbol(provider.symbol())?;
            }
        }

        self.call_result(call.result())?;
        write_count(&mut self.wire, call.arguments().len());

        for argument in call.arguments() {
            self.call_argument(argument)?;
        }

        self.phase_behaviors(call.phase_behaviors())?;

        write_count(&mut self.wire, call.dispatch_witnesses().len());

        for witness in call.dispatch_witnesses() {
            self.implementation(*witness)?;
        }

        match call.trait_dispatch() {
            Some(dispatch) => {
                self.wire.write_u32(1);
                self.implementation_requirement(dispatch)?;
            }
            None => self.wire.write_u32(0),
        }

        self.call_conversion(call.conversion())?;

        write_count(&mut self.wire, call.witnesses().len());

        for witness in call.witnesses() {
            self.implementation_requirement(witness.requirement())?;
            self.implementation(witness.witness())?;
        }

        Ok(())
    }

    fn call_conversion(
        &mut self,
        conversion: Option<bray_symbols::TypeId>,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match conversion {
            Some(target) => {
                self.wire.write_u32(1);
                self.ty(target)?;
            }
            None => self.wire.write_u32(0),
        }

        Ok(())
    }

    pub(super) fn callable_selection(
        &mut self,
        selection: &bray_ir::MirCallableSelection,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.callable_instance(selection.reference().instance())?;
        selection.reference().abi().visit(self)?;

        match selection.trait_dispatch() {
            Some(dispatch) => {
                self.wire.write_u32(1);
                self.implementation_requirement(dispatch)?;
            }
            None => self.wire.write_u32(0),
        }

        self.call_conversion(selection.conversion())?;
        write_count(&mut self.wire, selection.witnesses().len());

        for witness in selection.witnesses() {
            self.implementation(*witness)?;
        }

        Ok(())
    }

    pub(super) fn phase_behaviors(
        &mut self,
        behaviors: Option<&CallablePhaseBehaviors>,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let Some(behaviors) = behaviors else {
            self.wire.write_u32(0);

            return Ok(());
        };

        self.wire.write_u32(1);

        behaviors.visit(self)
    }

    pub(super) fn call_result(
        &mut self,
        result: BoundCallResult,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match result {
            BoundCallResult::Immediate(ty) => {
                self.wire.write_u32(0);
                self.ty(ty)?;
            }
            BoundCallResult::LazyFuture(future) => {
                self.wire.write_u32(1);
                self.ty(future.completion_type())?;
                self.ty(future.future_type())?;
            }
        }

        Ok(())
    }

    fn call_argument(&mut self, argument: &MirCallArgument) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match argument {
            MirCallArgument::Receiver { parameter, value } => {
                self.wire.write_u32(0);
                self.symbol((*parameter).into())?;
                self.operand(value)?;
            }
            MirCallArgument::Explicit { parameter, ordinal, value } => {
                self.wire.write_u32(1);

                match parameter {
                    Some(parameter) => {
                        self.wire.write_u32(1);
                        self.symbol((*parameter).into())?;
                    }
                    None => self.wire.write_u32(0),
                }

                self.wire.write_u32(*ordinal);
                self.operand(value)?;
            }
        }

        Ok(())
    }

    pub(super) fn callable_references(
        &mut self,
        references: &[bray_ir::MirCallableReference],
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        write_count(&mut self.wire, references.len());

        for reference in references {
            self.callable_instance(reference.instance())?;
            reference.abi().visit(self)?;
        }

        Ok(())
    }
}
