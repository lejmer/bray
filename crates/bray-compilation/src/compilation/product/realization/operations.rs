use bray_codegen::{
    CodegenCallableSignature, CodegenHelperMapping, CodegenInstance, CodegenOperationMapping, CodegenParameterMapping,
    CodegenResultMapping, CodegenSymbolKey, CodegenSymbolMapping, CodegenTarget, CodegenUnit,
    frame_creation_runtime_role,
};
use bray_ir::{
    MirAsyncOperation, MirCall, MirCallArgument, MirCallTarget, MirHelperReference, MirOperation, MirOperationId,
    MirOperationKind, MirSourceAnchor, MirUnit, MirUnitId, MirUnitKey,
};
use bray_symbols::{CallableAbi, TypeData, TypeId};

use super::super::super::CodegenPreparationError;
use super::super::super::Compilation;
use super::super::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use super::support::{
    dependency_symbol, direct_helper_symbol, helper_runtime_symbol, is_void_result, operation_result_type,
};
use super::types::CodegenTypeRealization;
use crate::compilation::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::CancellationToken;

impl Compilation {
    pub(super) fn codegen_operations(
        &self,
        unit: &CodegenUnit,
        target: &CodegenTarget,
        reachability: &ConcreteCodegenReachability,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CodegenOperationMapping>, CodegenPreparationError> {
        let mut mappings = Vec::new();

        for instance in unit.instances() {
            let realization = reachability.instance(instance.key()).ok_or_else(|| {
                ProductQueryFailure::missing(
                    ProductQueryContext::Instance(instance.key().clone()),
                    ProductDataKind::ConcreteInstance,
                )
            })?;

            for (operation, data) in instance.mir().operations_with_ids() {
                let references = data.kind().helper_references();

                let outgoing =
                    self.operation_outgoing_requirements(realization, operation, data.kind(), target, cancellation)?;

                let reported = match data.kind() {
                    MirOperationKind::Async(MirAsyncOperation::ReportCleanupIncident {
                        incident, declaration, ..
                    }) => Some((incident, *declaration)),
                    _ => None,
                };

                let source = match data.source() {
                    MirSourceAnchor::Source(origin) if matches!(data.kind(), MirOperationKind::PanicReport(_)) => {
                        Some(self.anchor_text(origin.source_anchor()))
                    }
                    _ => None,
                };

                let call_signature = match data.kind() {
                    MirOperationKind::Call(call) => {
                        self.variadic_call_signature(instance.mir(), data, call, realization, cancellation)?
                    }
                    _ => None,
                };

                if references.is_empty()
                    && outgoing.is_none()
                    && reported.is_none()
                    && source.is_none()
                    && call_signature.is_none()
                {
                    continue;
                }

                let helpers = references
                    .into_iter()
                    .map(|reference| {
                        let helper = self.codegen_helper(
                            instance,
                            operation,
                            data.kind(),
                            operation_result_type(instance.mir(), data),
                            realization,
                            reference,
                            target,
                            cancellation,
                        )?;

                        let helper = if let Some(CodegenSymbolKey::Instance(key)) = helper.symbol() {
                            let requirements = reachability.execution_requirements(key);
                            let cancellation_free = reachability.cancellation_free(key);

                            helper
                                .with_execution_requirements(requirements)
                                .with_cancellation_free(cancellation_free)
                        } else {
                            helper
                        };

                        Ok::<_, CodegenPreparationError>(helper)
                    })
                    .collect::<Result<Vec<_>, _>>()?;

                let report_format = if let Some((incident, declaration)) = reported {
                    let error = self.concrete_codegen_type(
                        incident.ty(),
                        realization.substitution(),
                        Some(realization),
                        cancellation,
                    )?;

                    Some(self.cleanup_report_format(error, declaration, target, cancellation)?)
                } else {
                    None
                };

                mappings.push(
                    CodegenOperationMapping::new(instance.key().clone(), operation, helpers)
                        .with_outgoing_requirements(outgoing)
                        .with_cleanup_report_format(report_format)
                        .with_source(source)
                        .with_call_signature(call_signature),
                );
            }
        }

        Ok(mappings)
    }

    /// Returns the types that a call passes and returns when it gives a variadic function more than the fixed arguments.
    fn variadic_call_signature(
        &self,
        mir: &MirUnit,
        operation: &MirOperation,
        call: &MirCall,
        realization: &ConcreteCodegenInstance,
        cancellation: &CancellationToken,
    ) -> Result<Option<CodegenCallableSignature>, CodegenPreparationError> {
        let abi = call.target().abi();

        if abi == CallableAbi::Bray {
            return Ok(None);
        }

        let concrete = |ty| self.concrete_codegen_type(ty, realization.substitution(), Some(realization), cancellation);

        let has_more_arguments = match call.target() {
            MirCallTarget::Indirect { callee, .. } => {
                let callee = concrete(mir.operand_type(callee).expect("a checked callee has a type"))?;

                let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(callee) else {
                    panic!("a checked callee has a callable type, got {callee:?}");
                };

                call.arguments().len() > callable.parameters().len()
            }
            _ => call
                .arguments()
                .iter()
                .any(|argument| matches!(argument, MirCallArgument::Explicit { parameter: None, .. })),
        };

        if !has_more_arguments {
            return Ok(None);
        }

        let mut arguments = call.arguments().iter().collect::<Vec<_>>();

        arguments.sort_by_key(|argument| match argument {
            MirCallArgument::Receiver { .. } => None,
            MirCallArgument::Explicit { ordinal, .. } => Some(*ordinal),
        });

        let parameters = arguments
            .into_iter()
            .map(|argument| {
                let ty = mir.operand_type(argument.value()).expect("a checked call argument has a type");

                Ok(CodegenParameterMapping::direct(concrete(ty)?, None, []))
            })
            .collect::<Result<Vec<_>, CodegenPreparationError>>()?;

        let result = match operation_result_type(mir, operation).map(concrete).transpose()? {
            Some(ty) if !is_void_result(self, ty)? => CodegenResultMapping::direct(ty, None, []),
            _ => CodegenResultMapping::Void,
        };

        Ok(Some(CodegenCallableSignature::new(parameters, result, abi, true)))
    }

    pub(super) fn classify_variadic_calls(
        &self,
        operations: Vec<CodegenOperationMapping>,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<Vec<CodegenOperationMapping>, CodegenPreparationError> {
        operations
            .into_iter()
            .map(|operation| {
                let Some(signature) = operation.call_signature().cloned() else {
                    return Ok(operation);
                };

                let signature = self.classify_codegen_signature(signature, realization)?;

                Ok(operation.with_call_signature(Some(signature)))
            })
            .collect()
    }

    pub(super) fn classify_codegen_symbols(
        &self,
        symbols: Vec<CodegenSymbolMapping>,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<Vec<CodegenSymbolMapping>, CodegenPreparationError> {
        let mut classified = Vec::with_capacity(symbols.len());

        for symbol in symbols {
            let (key, name, linkage, signature, native_entry) = symbol.into_parts();

            let signature = self.classify_codegen_signature(signature, realization)?;

            let mut symbol = CodegenSymbolMapping::new(key, name, linkage, signature);

            if let Some(native_entry) = native_entry {
                symbol = symbol.with_native_entry(native_entry);
            }

            classified.push(symbol);
        }

        Ok(classified)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "helper mapping joins its MIR operation and result with concrete ownership, selected reference, and target"
    )]
    pub(super) fn codegen_helper(
        &self,
        owner: &CodegenInstance,
        operation_id: MirOperationId,
        operation: &MirOperationKind,
        operation_result_type: Option<TypeId>,
        owner_realization: &ConcreteCodegenInstance,
        reference: MirHelperReference,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<CodegenHelperMapping, CodegenPreparationError> {
        let concrete_reference = self.concrete_codegen_helper_reference(owner_realization, &reference, cancellation)?;

        if concrete_reference.lifecycle_type().is_some()
            && self.codegen_lifecycle_is_trivial(&concrete_reference, cancellation)?
        {
            return Ok(CodegenHelperMapping::lowered(reference));
        }

        if owner_realization.ends_hidden_box(&concrete_reference, self.semantic_value_store()?) {
            return Ok(CodegenHelperMapping::hidden(reference));
        }

        if let Some(symbol) = direct_helper_symbol(owner, &reference) {
            return Ok(CodegenHelperMapping::new(reference, symbol));
        }

        if let Some(dependency) = self.concrete_codegen_helper_dependency(
            owner_realization,
            operation_id,
            operation,
            operation_result_type,
            &reference,
            target,
            cancellation,
        )? {
            if matches!(
                reference,
                MirHelperReference::AnonymousCallable(_) | MirHelperReference::DeclaredCallable(_)
            ) {
                let ty = operation_result_type.expect("callable value has its checked callable type");

                let values = self.semantic_value_store()?;
                let data = values.type_data(ty);

                let bray_symbols::TypeData::Callable(callable) = data else {
                    panic!("callable value must have its checked callable type");
                };

                if callable.execution() == bray_symbols::CallableExecution::Asynchronous {
                    return Ok(CodegenHelperMapping::new(
                        reference,
                        CodegenSymbolKey::FrameFactory(dependency.key().clone()),
                    ));
                }
            }

            if let MirHelperReference::TraitViewEntry(entry) = &reference
                && let bray_ir::MirTraitViewEntry::Callable(selection)
                | bray_ir::MirTraitViewEntry::Consuming(selection) = entry.as_ref()
            {
                use bray_binder::{BindingQueryContext, SymbolQueryProvider};

                let context = self.binding_context(cancellation)?;

                let signature = context
                    .resolve_symbol_query(
                        bray_symbols::SymbolQueryRequest::<bray_symbols::CallableSignatureQuery>::new(
                            selection.reference().instance().definition().callable_symbol(),
                        ),
                    )
                    .map_err(crate::compilation::binder::binding_query_error)?;

                if signature
                    .value()
                    .execution(context.semantic_values())
                    .expect("checked view callable retains its execution mode")
                    == bray_symbols::CallableExecution::Asynchronous
                {
                    return Ok(CodegenHelperMapping::new(
                        reference,
                        CodegenSymbolKey::FrameFactory(dependency.key().clone()),
                    ));
                }
            }

            return dependency_symbol(owner, dependency.key(), &reference)
                .map(|symbol| CodegenHelperMapping::new(reference, symbol));
        }

        if matches!(reference, MirHelperReference::CreateFrame(_)) {
            let symbol = self.frame_creation_symbol(owner, operation, &reference)?;

            return Ok(CodegenHelperMapping::new(reference, symbol));
        }

        panic!("checked native MissingHelperInstance contract failed: {:?}", reference)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "helper dependencies retain operation identity, result type, selected helper, target, and cancellation"
    )]
    pub(in crate::compilation::product) fn concrete_codegen_helper_dependency(
        &self,
        owner: &ConcreteCodegenInstance,
        operation_id: MirOperationId,
        operation: &MirOperationKind,
        operation_result_type: Option<TypeId>,
        reference: &MirHelperReference,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConcreteCodegenInstance>, CodegenPreparationError> {
        let concrete_reference = self.concrete_codegen_helper_reference(owner, reference, cancellation)?;

        let dependency = match &concrete_reference {
            MirHelperReference::AnonymousCallable(unit) => {
                let callable_type = operation_result_type.ok_or_else(|| {
                    ProductQueryFailure::missing(
                        ProductQueryContext::Operation {
                            instance: owner.key().clone(),
                            operation: operation_id,
                        },
                        ProductDataKind::OperationResultType,
                    )
                })?;

                self.concrete_codegen_anonymous_callable(owner, unit, callable_type)?
            }
            MirHelperReference::DeclaredCallable(_) | MirHelperReference::TraitViewEntry(_) => {
                let (selection, default) = match &concrete_reference {
                    MirHelperReference::TraitViewEntry(entry) => (entry.callable(), entry.default_provider()),
                    MirHelperReference::DeclaredCallable(selection) => (selection.as_ref(), None),
                    _ => unreachable!("only these helpers select a declared function"),
                };

                let demand = bray_codegen::DemandedCallableInstance::new(
                    bray_codegen::CodegenCallSite::Operation(operation_id),
                    selection.clone(),
                );

                match self.concrete_codegen_callee(owner, &demand, default, target, cancellation)? {
                    super::super::specialization::ConcreteCodegenCallee::Instance(instance)
                        if matches!(concrete_reference, MirHelperReference::TraitViewEntry(_)) =>
                    {
                        self.entered_through_trait(instance, cancellation)?
                    }
                    super::super::specialization::ConcreteCodegenCallee::Instance(instance) => instance,
                    super::super::specialization::ConcreteCodegenCallee::Conversion(_) => {
                        panic!("a function's address belongs to a function: {selection:?}")
                    }
                }
            }
            MirHelperReference::Predicate(reference) => {
                self.concrete_codegen_predicate(owner, operation, reference, target, cancellation)?
            }
            MirHelperReference::DefaultValue(provider) => {
                self.concrete_codegen_default_value(owner, operation_id, operation, *provider, target, cancellation)?
            }
            MirHelperReference::TypeForm(callable) | MirHelperReference::Conversion(callable) => {
                self.concrete_codegen_callable_data(owner, callable, target, cancellation)?
            }
            MirHelperReference::StandardLibrary(helper) => {
                self.concrete_standard_library_helper(*helper, target, cancellation)?
            }
            MirHelperReference::StaticFinalize(_)
            | MirHelperReference::Destroy(_)
            | MirHelperReference::ReleaseBuffer(_)
            | MirHelperReference::ReleaseOwnedStorage(_)
            | MirHelperReference::Cleanup { .. }
            | MirHelperReference::LifecycleFrame { .. } => {
                if self.codegen_lifecycle_is_trivial(&concrete_reference, cancellation)?
                    || owner.ends_hidden_box(&concrete_reference, self.semantic_value_store()?)
                {
                    return Ok(None);
                }

                self.concrete_codegen_lifecycle(concrete_reference, target)?
            }
            MirHelperReference::PanicReport
            | MirHelperReference::CreateFrame(_)
            | MirHelperReference::ComposeAwaitedFrame(_)
            | MirHelperReference::CommitAwaitedCompletion(_)
            | MirHelperReference::DestroyTerminalTask => return Ok(None),
        };

        Ok(Some(dependency))
    }

    pub(super) fn concrete_codegen_helper_reference(
        &self,
        owner: &ConcreteCodegenInstance,
        reference: &MirHelperReference,
        cancellation: &CancellationToken,
    ) -> Result<MirHelperReference, CodegenPreparationError> {
        let substitution = owner.substitution();

        Ok(match reference {
            MirHelperReference::StaticFinalize(ty) => MirHelperReference::StaticFinalize(self.concrete_codegen_type(
                *ty,
                substitution,
                Some(owner),
                cancellation,
            )?),
            MirHelperReference::Destroy(ty) => {
                MirHelperReference::Destroy(self.concrete_codegen_type(*ty, substitution, Some(owner), cancellation)?)
            }
            MirHelperReference::ReleaseBuffer(ty) => MirHelperReference::ReleaseBuffer(self.concrete_codegen_type(
                *ty,
                substitution,
                Some(owner),
                cancellation,
            )?),
            MirHelperReference::ReleaseOwnedStorage(ty) => MirHelperReference::ReleaseOwnedStorage(
                self.concrete_codegen_type(*ty, substitution, Some(owner), cancellation)?,
            ),
            MirHelperReference::Cleanup { phase, ty } => MirHelperReference::Cleanup {
                phase: *phase,
                ty: self.concrete_codegen_type(*ty, substitution, Some(owner), cancellation)?,
            },
            MirHelperReference::LifecycleFrame { role, ty } => MirHelperReference::LifecycleFrame {
                role: *role,
                ty: self.concrete_codegen_type(*ty, substitution, Some(owner), cancellation)?,
            },
            MirHelperReference::AnonymousCallable(_)
            | MirHelperReference::DeclaredCallable(_)
            | MirHelperReference::TraitViewEntry(_)
            | MirHelperReference::DefaultValue(_)
            | MirHelperReference::Predicate(_)
            | MirHelperReference::TypeForm(_)
            | MirHelperReference::Conversion(_)
            | MirHelperReference::StandardLibrary(_)
            | MirHelperReference::PanicReport
            | MirHelperReference::CreateFrame(_)
            | MirHelperReference::ComposeAwaitedFrame(_)
            | MirHelperReference::CommitAwaitedCompletion(_)
            | MirHelperReference::DestroyTerminalTask => reference.clone(),
        })
    }

    fn frame_creation_symbol(
        &self,
        owner: &CodegenInstance,
        operation: &MirOperationKind,
        reference: &MirHelperReference,
    ) -> Result<CodegenSymbolKey, CodegenPreparationError> {
        let MirOperationKind::Async(MirAsyncOperation::CreateFrame { initializer, .. }) = operation else {
            panic!("checked native MissingHelperInstance contract failed: {:?}", reference,);
        };

        frame_creation_runtime_role(initializer)
            .map(|role| helper_runtime_symbol(owner, role))
            .ok_or_else(|| panic!("checked native MissingHelperInstance contract failed: {:?}", reference))
    }

    pub(in crate::compilation) fn codegen_generated_lifecycle_mir(
        &self,
        instance: &bray_codegen::CodegenInstanceKey,
        reference: &MirHelperReference,
        unit: MirUnitId,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, CodegenPreparationError> {
        self.codegen_generated_lifecycle(instance, reference, unit, cancellation)
            .map(|mir| mir.as_ref().clone())
    }

    pub(super) fn codegen_generated_lifecycle(
        &self,
        instance: &bray_codegen::CodegenInstanceKey,
        reference: &MirHelperReference,
        unit: MirUnitId,
        cancellation: &CancellationToken,
    ) -> Result<std::sync::Arc<MirUnit>, CodegenPreparationError> {
        let MirUnitKey::GeneratedLifecycle(key) = instance.template() else {
            return Err(ProductQueryFailure::missing(
                ProductQueryContext::Instance(instance.clone()),
                ProductDataKind::GeneratedLifecycleInstance,
            )
            .into());
        };

        let actual_role = bray_ir::MirGeneratedLifecycleRole::from_reference(reference);

        if Some(key.role()) != actual_role {
            panic!(
                "product LifecycleRoleMismatch construction failed: instance={:?}, expected={:?}, actual={:?}",
                instance,
                Some(key.role()),
                actual_role
            );
        }

        let query = (instance.clone(), unit);
        let cell = self.state.generated_lifecycle.cell(query.clone());

        let result = cell.get_or_compute_requested(
            &self.state.fact_runtime,
            crate::fact::CompilationFactKey::GeneratedLifecycle(query.0, query.1),
            cancellation,
            |cancellation| {
                Ok(
                    super::synthetic::CompilationSyntheticLoweringContext::new(self, None, cancellation)
                        .and_then(|context| {
                            bray_lowering::lower_lifecycle(
                                &context,
                                instance.template().clone(),
                                reference,
                                unit,
                                instance.target(),
                            )
                        })
                        .map(std::sync::Arc::new),
                )
            },
        )?;

        result.as_ref().map(std::sync::Arc::clone).map_err(Clone::clone)
    }
}
