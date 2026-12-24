use bray_symbols::DefaultValueProvider;

use bray_bound_tree::{BoundCallResult, BoundFutureConstruction, SelectedImplementationWitness};
use bray_ir::{MirCall, MirCallArgument, MirCallTarget, MirCallableReference};
use bray_symbols::{AnySymbolId, CallablePhaseBehaviors, SemanticDecoder, SemanticValue};

use crate::{ExecutableTemplateField, InterfaceSymbolResolver};

use super::super::support::{read_bool, read_u32, unknown_tag};
use super::unit::{Decoder, ExecutableTemplateDecodeError};

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn call(&mut self) -> Result<MirCall, ExecutableTemplateDecodeError> {
        let cleanup = read_bool(&mut self.reader, ExecutableTemplateField::CallCleanup)?;
        let takes_present = read_bool(&mut self.reader, ExecutableTemplateField::CallPresentCompletion)?;

        let invocation = SemanticValue::decode(self)?;

        let field = ExecutableTemplateField::CallTarget;

        let target = match read_u32(&mut self.reader, field)? {
            5 => MirCallTarget::Lifecycle {
                role: match read_u32(&mut self.reader, ExecutableTemplateField::GeneratedLifecycleRole)? {
                    0 => bray_ir::MirGeneratedLifecycleRole::Quiesce,
                    2 => bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer,
                    1 => bray_ir::MirGeneratedLifecycleRole::Destroy(bray_ir::MirDestructionDisposition::Dynamic),
                    3 => bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution),
                    other => return Err(unknown_tag(ExecutableTemplateField::GeneratedLifecycleRole, other)),
                },
                ty: self.ty()?,
            },
            0 => MirCallTarget::Direct(MirCallableReference::new(self.callable_instance()?, self.value()?)),
            1 => MirCallTarget::Indirect { callee: self.operand()?, abi: self.value()? },
            2 => MirCallTarget::Runtime(self.runtime_reference()?),
            4 => MirCallTarget::Predicate(
                match read_u32(&mut self.reader, ExecutableTemplateField::PredicateReference)? {
                    0 => bray_ir::MirPredicateReference::Clause {
                        callable: MirCallableReference::new(self.callable_instance()?, self.value()?),
                        ordinal: bray_symbols::SymbolOrdinal::new(read_u32(
                            &mut self.reader,
                            ExecutableTemplateField::PredicateClauseOrdinal,
                        )?),
                    },
                    1 => {
                        let definition = self.symbol_as(bray_symbols::PredicateDefinitionSymbolId::try_from_any)?;

                        let predicate = bray_symbols::PredicateInstanceData::new(definition, self.substitution()?);

                        let field = ExecutableTemplateField::CallTraitDispatch;

                        let requirement = match read_u32(&mut self.reader, field)? {
                            0 => None,
                            1 => Some(self.implementation_requirement()?),
                            other => return Err(unknown_tag(field, other)),
                        };

                        bray_ir::MirPredicateReference::Predicate(predicate.with_requirement(requirement))
                    }
                    2 => {
                        let term = self.constant_term()?;
                        let count = self.count(ExecutableTemplateField::PredicateConditionTypeCount)?;
                        let mut types = self.items(count)?;

                        for _ in 0..count {
                            types.push(self.ty()?);
                        }

                        bray_ir::MirPredicateReference::condition(term, types)
                    }
                    other => return Err(unknown_tag(ExecutableTemplateField::PredicateReference, other)),
                },
            ),
            3 => {
                let field = ExecutableTemplateField::DefaultValueOwner;

                let owner = match read_u32(&mut self.reader, field)? {
                    0 => bray_ir::MirDefaultOwner::Callable(self.callable_selection()?),
                    1 => bray_ir::MirDefaultOwner::Type {
                        target: self.construction_target()?,
                        ty: self.ty()?,
                    },
                    other => return Err(unknown_tag(field, other)),
                };

                let provider = self.symbol_as(|symbol| match symbol {
                    AnySymbolId::StructFieldDefaultProvider(provider) => {
                        Some(DefaultValueProvider::StructField(provider))
                    }
                    AnySymbolId::UnionPayloadDefaultProvider(provider) => {
                        Some(DefaultValueProvider::UnionPayload(provider))
                    }
                    AnySymbolId::CallableParameterDefaultProvider(provider) => {
                        Some(DefaultValueProvider::CallableParameter(provider))
                    }
                    _ => None,
                })?;

                MirCallTarget::DefaultValue { owner, provider }
            }
            other => return Err(unknown_tag(field, other)),
        };

        let result = self.call_result()?;
        let argument_count = self.count(ExecutableTemplateField::CallArgumentCount)?;
        let mut arguments = self.items(argument_count)?;

        for _ in 0..argument_count {
            arguments.push(self.call_argument()?);
        }

        let phase_behaviors = self.phase_behaviors()?;

        let dispatch_count = self.count(ExecutableTemplateField::WitnessCount)?;
        let mut dispatch_witnesses = self.items(dispatch_count)?;

        for _ in 0..dispatch_count {
            dispatch_witnesses.push(self.implementation()?);
        }

        let field = ExecutableTemplateField::CallTraitDispatch;

        let trait_dispatch = match read_u32(&mut self.reader, field)? {
            0 => None,
            1 => Some(self.implementation_requirement()?),
            other => return Err(unknown_tag(field, other)),
        };

        let conversion = self.call_conversion()?;

        let witness_count = self.count(ExecutableTemplateField::WitnessCount)?;
        let mut witnesses = self.items(witness_count)?;

        for _ in 0..witness_count {
            witnesses.push(SelectedImplementationWitness::new(
                self.implementation_requirement()?,
                self.implementation()?,
            ));
        }

        let call = MirCall::imported(
            target,
            result,
            arguments,
            phase_behaviors,
            dispatch_witnesses,
            trait_dispatch,
            conversion,
            witnesses,
        )
        .with_cleanup(cleanup)
        .with_invocation(invocation);

        Ok(if takes_present {
            call.with_present_completion()
        } else {
            call
        })
    }

    fn call_conversion(&mut self) -> Result<Option<bray_symbols::TypeId>, ExecutableTemplateDecodeError> {
        Ok(match read_u32(&mut self.reader, ExecutableTemplateField::CallConversion)? {
            0 => None,
            1 => Some(self.ty()?),
            other => return Err(unknown_tag(ExecutableTemplateField::CallConversion, other)),
        })
    }

    pub(super) fn callable_selection(
        &mut self,
    ) -> Result<bray_ir::MirCallableSelection, ExecutableTemplateDecodeError> {
        let reference = MirCallableReference::new(self.callable_instance()?, self.value()?);

        let field = ExecutableTemplateField::CallableDispatch;

        let dispatch = match read_u32(&mut self.reader, field)? {
            0 => None,
            1 => Some(self.implementation_requirement()?),
            other => return Err(unknown_tag(field, other)),
        };

        let conversion = self.call_conversion()?;
        let count = self.count(ExecutableTemplateField::WitnessCount)?;
        let mut witnesses = self.items(count)?;

        for _ in 0..count {
            witnesses.push(self.implementation()?);
        }

        Ok(bray_ir::MirCallableSelection::new(reference, dispatch, conversion, witnesses))
    }

    pub(super) fn phase_behaviors(&mut self) -> Result<Option<CallablePhaseBehaviors>, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::CallablePhaseBehaviors;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(None),
            1 => SemanticValue::decode(self).map(Some),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn outgoing_owner(&mut self) -> Result<bray_ir::MirOutgoingOwner, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::OutgoingOwner;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(bray_ir::MirOutgoingOwner::Value(self.ty()?)),
            1 => Ok(bray_ir::MirOutgoingOwner::Invocation {
                selection: self.callable_selection()?,
                result: self.call_result()?,
            }),
            2 => Ok(bray_ir::MirOutgoingOwner::FrameFactory(self.operand()?)),
            3 => Ok(bray_ir::MirOutgoingOwner::Contents(self.ty()?)),
            4 => Ok(bray_ir::MirOutgoingOwner::Held(self.operand()?)),
            5 => Ok(bray_ir::MirOutgoingOwner::Unused(self.operand()?)),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn call_result(&mut self) -> Result<BoundCallResult, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::CallResult;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(BoundCallResult::Immediate(self.ty()?)),
            1 => Ok(BoundCallResult::LazyFuture(BoundFutureConstruction::new(
                self.ty()?,
                self.ty()?,
            ))),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn call_argument(&mut self) -> Result<MirCallArgument, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::CallArgument;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirCallArgument::Receiver {
                parameter: self.exact_symbol()?,
                value: self.operand()?,
            }),
            1 => {
                let field = ExecutableTemplateField::CallArgumentParameter;

                let parameter = match read_u32(&mut self.reader, field)? {
                    0 => None,
                    1 => Some(self.exact_symbol()?),
                    other => return Err(unknown_tag(field, other)),
                };

                Ok(MirCallArgument::Explicit {
                    parameter,
                    ordinal: read_u32(&mut self.reader, ExecutableTemplateField::CallArgumentOrdinal)?,
                    value: self.operand()?,
                })
            }
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn callable_references(&mut self) -> Result<Vec<MirCallableReference>, ExecutableTemplateDecodeError> {
        let count = self.count(ExecutableTemplateField::CallableReferenceCount)?;
        let mut references = self.items(count)?;

        for _ in 0..count {
            references.push(MirCallableReference::new(self.callable_instance()?, self.value()?));
        }

        Ok(references)
    }
}
