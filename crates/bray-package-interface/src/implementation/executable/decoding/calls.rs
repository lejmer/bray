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

        let invocation = SemanticValue::decode(self)?;

        let target = match read_u32(&mut self.reader)? {
            5 => MirCallTarget::Lifecycle {
                role: match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirGeneratedLifecycleRole::Quiesce,
                    2 => bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer,
                    1 => bray_ir::MirGeneratedLifecycleRole::Destroy(bray_ir::MirDestructionDisposition::Dynamic),
                    other => return Err(unknown_tag(ExecutableTemplateField::GeneratedLifecycleRole, other)),
                },
                ty: self.ty()?,
            },
            0 => MirCallTarget::Direct(MirCallableReference::new(self.callable_instance()?, self.value()?)),
            1 => MirCallTarget::Indirect { callee: self.operand()?, abi: self.value()? },
            2 => MirCallTarget::Runtime(self.runtime_reference()?),
            4 => MirCallTarget::Predicate(match read_u32(&mut self.reader)? {
                0 => bray_ir::MirPredicateReference::Clause {
                    callable: MirCallableReference::new(self.callable_instance()?, self.value()?),
                    ordinal: bray_symbols::SymbolOrdinal::new(read_u32(&mut self.reader)?),
                },
                1 => {
                    let definition = self.symbol_as(bray_symbols::PredicateDefinitionSymbolId::try_from_any)?;

                    bray_ir::MirPredicateReference::Predicate(bray_symbols::PredicateInstanceData::new(
                        definition,
                        self.substitution()?,
                    ))
                }
                2 => {
                    let term = self.constant_term()?;
                    let count = self.count()?;
                    let mut types = self.items(count)?;

                    for _ in 0..count {
                        types.push(self.ty()?);
                    }

                    bray_ir::MirPredicateReference::condition(term, types)
                }
                other => return Err(unknown_tag(ExecutableTemplateField::PredicateReference, other)),
            }),
            3 => {
                let owner = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirDefaultOwner::Callable(self.callable_selection()?),
                    1 => bray_ir::MirDefaultOwner::Type {
                        target: self.construction_target()?,
                        ty: self.ty()?,
                    },
                    other => return Err(unknown_tag(ExecutableTemplateField::DefaultValueOwner, other)),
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
            other => return Err(unknown_tag(ExecutableTemplateField::CallTarget, other)),
        };

        let result = self.call_result()?;
        let argument_count = self.count()?;
        let mut arguments = self.items(argument_count)?;

        for _ in 0..argument_count {
            arguments.push(self.call_argument()?);
        }

        let phase_behaviors = self.phase_behaviors()?;

        let dispatch_count = self.count()?;
        let mut dispatch_witnesses = self.items(dispatch_count)?;

        for _ in 0..dispatch_count {
            dispatch_witnesses.push(self.implementation()?);
        }

        let trait_dispatch = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.trait_dispatch()?),
            other => return Err(unknown_tag(ExecutableTemplateField::CallTraitDispatch, other)),
        };

        let intrinsic = self.call_intrinsic()?;

        let witness_count = self.count()?;
        let mut witnesses = self.items(witness_count)?;

        for _ in 0..witness_count {
            witnesses.push(SelectedImplementationWitness::new(
                self.implementation_requirement()?,
                self.implementation()?,
            ));
        }

        Ok(MirCall::imported(
            target,
            result,
            arguments,
            phase_behaviors,
            dispatch_witnesses,
            trait_dispatch,
            intrinsic,
            witnesses,
        )
        .with_cleanup(cleanup)
        .with_invocation(invocation))
    }

    fn call_intrinsic(&mut self) -> Result<Option<bray_ir::MirCallIntrinsic>, ExecutableTemplateDecodeError> {
        Ok(match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(bray_ir::MirCallIntrinsic::Unary(self.unary_operator()?)),
            2 => Some(bray_ir::MirCallIntrinsic::Binary(self.binary_operator()?)),
            3 => Some(bray_ir::MirCallIntrinsic::Conversion(self.ty()?)),
            4 => Some(bray_ir::MirCallIntrinsic::Comparison {
                less: self.exact_symbol()?,
                equal: self.exact_symbol()?,
                greater: self.exact_symbol()?,
            }),
            other => return Err(unknown_tag(ExecutableTemplateField::CallIntrinsic, other)),
        })
    }

    pub(super) fn callable_selection(
        &mut self,
    ) -> Result<bray_ir::MirCallableSelection, ExecutableTemplateDecodeError> {
        let reference = MirCallableReference::new(self.callable_instance()?, self.value()?);

        let dispatch = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.trait_dispatch()?),
            other => return Err(unknown_tag(ExecutableTemplateField::CallableDispatch, other)),
        };

        let intrinsic = self.call_intrinsic()?;
        let count = self.count()?;
        let mut witnesses = self.items(count)?;

        for _ in 0..count {
            witnesses.push(self.implementation()?);
        }

        Ok(bray_ir::MirCallableSelection::new(reference, dispatch, intrinsic, witnesses))
    }

    pub(super) fn phase_behaviors(&mut self) -> Result<Option<CallablePhaseBehaviors>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(None),
            1 => SemanticValue::decode(self).map(Some),
            other => Err(unknown_tag(ExecutableTemplateField::CallablePhaseBehaviors, other)),
        }
    }

    pub(super) fn outgoing_owner(&mut self) -> Result<bray_ir::MirOutgoingOwner, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_ir::MirOutgoingOwner::Value(self.ty()?)),
            1 => Ok(bray_ir::MirOutgoingOwner::Invocation {
                selection: self.callable_selection()?,
                result: self.call_result()?,
            }),
            2 => Ok(bray_ir::MirOutgoingOwner::FrameFactory(self.operand()?)),
            other => Err(unknown_tag(ExecutableTemplateField::OutgoingOwner, other)),
        }
    }

    pub(super) fn call_result(&mut self) -> Result<BoundCallResult, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(BoundCallResult::Immediate(self.ty()?)),
            1 => Ok(BoundCallResult::LazyFuture(BoundFutureConstruction::new(
                self.ty()?,
                self.ty()?,
            ))),
            other => Err(unknown_tag(ExecutableTemplateField::CallResult, other)),
        }
    }

    fn call_argument(&mut self) -> Result<MirCallArgument, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirCallArgument::Receiver {
                parameter: self.exact_symbol()?,
                value: self.operand()?,
            }),
            1 => {
                let parameter = match read_u32(&mut self.reader)? {
                    0 => None,
                    1 => Some(self.exact_symbol()?),
                    other => return Err(unknown_tag(ExecutableTemplateField::CallArgumentParameter, other)),
                };

                Ok(MirCallArgument::Explicit {
                    parameter,
                    ordinal: read_u32(&mut self.reader)?,
                    value: self.operand()?,
                })
            }
            other => Err(unknown_tag(ExecutableTemplateField::CallArgument, other)),
        }
    }

    pub(super) fn callable_references(&mut self) -> Result<Vec<MirCallableReference>, ExecutableTemplateDecodeError> {
        let count = self.count()?;
        let mut references = self.items(count)?;

        for _ in 0..count {
            references.push(MirCallableReference::new(self.callable_instance()?, self.value()?));
        }

        Ok(references)
    }
}
