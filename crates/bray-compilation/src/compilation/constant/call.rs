use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_checker::{
    CheckerRequestContext, ConstantCallRequest, ConstantCallResolution, ConstantCallResolver,
    ConstantReferenceResolution, ConstantTemplateResolver, EvaluatedConstantCall, evaluate_constant_call,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_package_interface::InterfaceConstantCode;
use bray_symbols::{CallableConstness, CallableSignatureQuery, SymbolQueryRequest, TypeData};

use super::super::Compilation;
use super::super::binder::binding_query_error;
use super::super::checker::{checker_query_error, checker_result};
use super::super::template::template_result;

use super::code::imported_code;
use crate::fact::{
    CancellationToken, CompilationFactKey, ConstantCallQueryKey, FactQueryError, ImportedConstantCodeAddress,
};

type CheckerQueryError = bray_checker::CheckerQueryError<FactQueryError>;
type CheckerQueryResult<T> = bray_checker::CheckerQueryResult<T, FactQueryError>;

/// The code that a constant call runs, with the span that its evaluation diagnostics fall back to.
type CodeTemplate = (
    DiagnosticResult<Option<bray_bound_tree::CheckedTemplate>>,
    Option<bray_source::SourceSpan>,
);

pub(in crate::compilation) struct CompilationConstantCallResolver<'compilation> {
    compilation: &'compilation Compilation,
    cancellation: &'compilation CancellationToken,
    substitution: Option<bray_symbols::GenericSubstitutionId>,
    implementation_witnesses: &'compilation [bray_symbols::ImplementationInstanceId],
}

impl<'compilation> CompilationConstantCallResolver<'compilation> {
    pub(in crate::compilation) const fn new(
        compilation: &'compilation Compilation,
        cancellation: &'compilation CancellationToken,
    ) -> Self {
        Self {
            compilation,
            cancellation,
            substitution: None,
            implementation_witnesses: &[],
        }
    }

    pub(in crate::compilation) const fn with_implementation_witnesses(
        mut self,
        witnesses: &'compilation [bray_symbols::ImplementationInstanceId],
    ) -> Self {
        self.implementation_witnesses = witnesses;

        self
    }

    fn substitute_implementation(
        &self,
        values: &bray_symbols::SemanticValueStore,
        witness: bray_symbols::ImplementationInstanceId,
    ) -> CheckerQueryResult<bray_symbols::ImplementationInstanceId> {
        Ok(self
            .substitution
            .map(|parent| values.substitute_implementation_instance(witness, parent))
            .transpose()
            .map_err(|error| checker_call_query_error(error.into()))?
            .unwrap_or(witness))
    }

    pub(in crate::compilation) const fn with_substitution(
        mut self,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> Self {
        self.substitution = Some(substitution);

        self
    }
}

impl ConstantCallResolver for CompilationConstantCallResolver<'_> {
    type UpstreamError = FactQueryError;

    fn is_constant_callable(&self, callable: bray_symbols::CallableInstanceData) -> CheckerQueryResult<bool> {
        self.compilation
            .is_constant_callable(callable, self.cancellation)
            .map_err(checker_call_query_error)
    }

    fn contract(
        &self,
        target: &bray_checker::ConstantCallTarget,
        selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
        implementation_witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_checker::ConstantCallContract>>> {
        self.compilation
            .constant_call_contract(
                target,
                selected_implementation,
                &implementation_witnesses
                    .iter()
                    .chain(self.implementation_witnesses)
                    .copied()
                    .collect::<Vec<_>>(),
                self.cancellation,
            )
            .map_err(checker_call_query_error)
    }

    fn resolve(&self, request: &ConstantCallRequest) -> CheckerQueryResult<ConstantCallResolution> {
        let values = self.compilation.semantic_value_store().map_err(checker_call_query_error)?;

        let selected = request.target().substitution();

        let selected = self
            .substitution
            .map(|parent| values.substitute_generic_substitution(selected, parent))
            .transpose()
            .map_err(|error| checker_call_query_error(error.into()))?
            .unwrap_or(selected);

        let target = match request.target() {
            bray_checker::ConstantCallTarget::Declaration(callable) => {
                let callable = bray_symbols::CallableInstanceData::new(callable.definition(), selected);

                if !request.is_observation() && !self.is_constant_callable(callable)? {
                    return Ok(ConstantCallResolution::Ineligible(DiagnosticBag::new()));
                }

                bray_checker::ConstantCallTarget::Declaration(callable)
            }
            bray_checker::ConstantCallTarget::Code(code) => {
                let instantiate = |ty| {
                    self.substitution
                        .map_or(Ok(ty), |parent| values.substitute_type(ty, parent))
                        .map_err(|error| checker_call_query_error(error.into()))
                };

                let ty = instantiate(code.ty)?;

                let TypeData::Callable(callable) = values.type_data(ty) else {
                    panic!("code has a callable type: {code:?}");
                };

                if callable.constness() != CallableConstness::Constant {
                    return Ok(ConstantCallResolution::Ineligible(DiagnosticBag::new()));
                }

                bray_checker::ConstantCallTarget::Code(bray_symbols::ConstantCode {
                    ty,
                    substitution: selected,
                    subject: code.subject.map(instantiate).transpose()?,
                    ..*code
                })
            }
            bray_checker::ConstantCallTarget::Default(provider, _) => {
                bray_checker::ConstantCallTarget::Default(*provider, selected)
            }
            bray_checker::ConstantCallTarget::Predicate(predicate) => bray_checker::ConstantCallTarget::Predicate(
                bray_symbols::PredicateInstanceData::new(predicate.definition(), selected),
            ),
        };

        let witness = request
            .selected_implementation()
            .map(|witness| self.substitute_implementation(values, witness))
            .transpose()?;

        let witnesses = request
            .implementation_witnesses()
            .iter()
            .chain(self.implementation_witnesses)
            .copied()
            .map(|witness| self.substitute_implementation(values, witness))
            .collect::<Result<Vec<_>, _>>()?;

        let request = ConstantCallRequest::new(
            target,
            witness,
            request.arguments().iter().copied(),
            request.result_type(),
            request.limits(),
        )
        .with_implementation_witnesses(witnesses)
        .with_observation(request.is_observation())
        .with_checked_caller(request.has_checked_caller())
        .with_memory(request.memory());

        match self.compilation.constant_call_with_cancellation(&request, self.cancellation) {
            Ok(result) => match result.value() {
                Some(value) => Ok(ConstantCallResolution::Evaluated(DiagnosticResult::new(
                    value.clone(),
                    result.diagnostics().clone(),
                ))),
                None => Ok(ConstantCallResolution::Ineligible(result.diagnostics().clone())),
            },
            Err(FactQueryError::Cycle(_)) => Ok(ConstantCallResolution::Cycle),
            Err(error) => Err(checker_call_query_error(error)),
        }
    }
}

pub(in crate::compilation) struct CompilationConstantTemplateResolver<'compilation> {
    calls: CompilationConstantCallResolver<'compilation>,
    implementation_witnesses: &'compilation [bray_symbols::ImplementationInstanceId],
}

impl<'compilation> CompilationConstantTemplateResolver<'compilation> {
    pub(in crate::compilation) const fn new(
        compilation: &'compilation Compilation,
        cancellation: &'compilation CancellationToken,
    ) -> Self {
        Self {
            calls: CompilationConstantCallResolver::new(compilation, cancellation),
            implementation_witnesses: &[],
        }
    }

    pub(in crate::compilation) fn with_implementation_witnesses(
        mut self,
        witnesses: &'compilation [bray_symbols::ImplementationInstanceId],
    ) -> Self {
        self.implementation_witnesses = witnesses;
        self.calls = self.calls.with_implementation_witnesses(witnesses);

        self
    }
}

impl ConstantCallResolver for CompilationConstantTemplateResolver<'_> {
    type UpstreamError = FactQueryError;

    fn is_constant_callable(&self, callable: bray_symbols::CallableInstanceData) -> CheckerQueryResult<bool> {
        self.calls.is_constant_callable(callable)
    }

    fn contract(
        &self,
        target: &bray_checker::ConstantCallTarget,
        selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
        implementation_witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_checker::ConstantCallContract>>> {
        self.calls.contract(target, selected_implementation, implementation_witnesses)
    }

    fn resolve(&self, request: &ConstantCallRequest) -> CheckerQueryResult<ConstantCallResolution> {
        self.calls.resolve(request)
    }
}

impl ConstantTemplateResolver for CompilationConstantTemplateResolver<'_> {
    fn requirement_template(
        &self,
        target: &bray_checker::ConstantCallTarget,
        index: usize,
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_bound_tree::CheckedTemplate>>> {
        self.calls
            .compilation
            .constant_requirement_template(target, index, self.calls.cancellation)
            .map_err(checker_call_query_error)
    }

    fn resolve_constant(
        &self,
        instance: bray_symbols::ConstantInstanceKey,
        call_depth: u32,
    ) -> CheckerQueryResult<DiagnosticResult<ConstantReferenceResolution>> {
        match self
            .calls
            .compilation
            .constant_instance_with_call_depth(instance, call_depth, self.calls.cancellation)
        {
            Ok(result) => Ok(DiagnosticResult::new(
                ConstantReferenceResolution::Evaluated(result.value().clone()),
                result.diagnostics().clone(),
            )),
            Err(FactQueryError::Cycle(_)) => {
                Ok(DiagnosticResult::without_diagnostics(ConstantReferenceResolution::Cycle {
                    definition: self
                        .calls
                        .compilation
                        .constant_definition_span(instance.definition())
                        .map_err(checker_call_query_error)?,
                }))
            }
            Err(error) => Err(checker_call_query_error(error)),
        }
    }

    fn resolve_trait_constant(
        &self,
        requirement: bray_symbols::ImplementationRequirementKey,
        member: bray_symbols::TraitConstantMemberSymbolId,
        selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
        call_depth: u32,
    ) -> CheckerQueryResult<DiagnosticResult<ConstantReferenceResolution>> {
        let context = self
            .calls
            .compilation
            .checker_context(self.calls.cancellation)
            .map_err(checker_call_query_error)?
            .with_implementation_witnesses(self.implementation_witnesses.iter().copied());

        let mut normalizer = bray_checker::TypeNormalizer::new(&context, None);
        let subject = normalizer.normalize_type(requirement.subject())?;

        let application = normalizer.normalize_trait_application(requirement.trait_application())?;

        let requirement = bray_symbols::ImplementationRequirementKey::new(subject, application);
        let mut diagnostics = normalizer.take_diagnostics();

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(ConstantReferenceResolution::Invalid, diagnostics));
        }

        let selected_implementation = if selected_implementation.is_some() || self.implementation_witnesses.is_empty() {
            selected_implementation
        } else {
            let context = self
                .calls
                .compilation
                .binding_context(self.calls.cancellation)
                .map_err(checker_call_query_error)?;

            super::super::implementation::matching_implementation_witness(
                &context,
                requirement,
                self.implementation_witnesses,
            )
            .map_err(checker_call_query_error)?
        };

        let term = self
            .calls
            .compilation
            .semantic_value_store()
            .map_err(checker_call_query_error)?
            .intern_constant_term(bray_symbols::ConstantTermData::TraitConstant { requirement, member })
            .map_err(|error| checker_call_query_error(FactQueryError::SemanticValueStore(error)))?;

        let result = self
            .calls
            .compilation
            .resolve_constant_term_reference(
                term,
                selected_implementation,
                call_depth,
                self.calls.cancellation,
                &mut diagnostics,
            )
            .map_err(checker_call_query_error)?;

        Ok(DiagnosticResult::new(result, diagnostics))
    }

    fn resolve_static(
        &self,
        declaration: bray_symbols::StaticSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::StaticReferenceSelection>> {
        let binding_context = self
            .calls
            .compilation
            .binding_context(self.calls.cancellation)
            .map_err(checker_call_query_error)?;

        let source = self
            .calls
            .compilation
            .static_initializer_key(declaration)
            .map_err(checker_call_query_error)?
            .map(|key| {
                let source = key.source();

                source.span()
            });

        let (selection, diagnostics) = self
            .calls
            .compilation
            .static_reference_selection(declaration, substitution, self.calls.cancellation, &binding_context, source)
            .map_err(checker_call_query_error)?;

        if selection.closed_instance().is_none() {
            panic!("Constant-evaluation inputs do not describe the requested bound unit. in resolve_static");
        }

        Ok(DiagnosticResult::new(selection, diagnostics))
    }

    fn requirement_entry(
        &self,
        target: &bray_checker::ConstantCallTarget,
        index: usize,
    ) -> CheckerQueryResult<bray_checker::ConstantContractEntry> {
        self.calls
            .compilation
            .constant_requirement_entry(target, index, self.calls.cancellation)
            .map_err(checker_call_query_error)
    }
}

fn checker_call_query_error(error: FactQueryError) -> CheckerQueryError {
    checker_query_error(error)
}

impl Compilation {
    pub(in crate::compilation) fn is_constant_callable(
        &self,
        callable: bray_symbols::CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        if let Some(constant) = self.type_form_is_constant(callable, cancellation)? {
            return Ok(constant);
        }

        self.declares_constant_callable(callable.definition(), cancellation)
    }

    pub(in crate::compilation) fn declares_constant_callable(
        &self,
        definition: bray_symbols::CallableDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;

        let signature = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(definition.callable_symbol()))
            .map_err(binding_query_error)?;

        signature
            .value()
            .constness(values)
            .map(|constness| constness == CallableConstness::Constant)
            .map_err(FactQueryError::from)
    }

    pub(in crate::compilation) fn constant_call_with_cancellation(
        &self,
        request: &ConstantCallRequest,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<Option<EvaluatedConstantCall>>>, FactQueryError> {
        let key = ConstantCallQueryKey::new(
            request.target().clone(),
            request.selected_implementation(),
            Arc::from(request.arguments()),
            request.result_type(),
            self.requested_target().profile().clone(),
            request.limits(),
        )
        .with_implementation_witnesses(request.implementation_witnesses())
        .with_observation(request.is_observation())
        .with_checked_caller(request.has_checked_caller())
        .with_memory(request.memory());

        let cell = self.state.constant_calls.cell(key.clone());

        let published = cell.get_or_compute_with_cycle_key(
            &self.state.fact_runtime,
            CompilationFactKey::ConstantCall(Arc::new(key.clone())),
            CompilationFactKey::ConstantCallCycle(Arc::new(key.dependency_key())),
            cancellation,
            || self.compute_constant_call(&key, cancellation).map(Arc::new),
        )?;

        Ok(Arc::clone(published))
    }

    fn compute_constant_call(
        &self,
        key: &ConstantCallQueryKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<EvaluatedConstantCall>>, FactQueryError> {
        let target = key.invocation();

        let checked_contract = self.constant_call_contract(
            target,
            key.selected_implementation(),
            key.implementation_witnesses(),
            cancellation,
        )?;

        let Some(contract) = checked_contract.value() else {
            return Ok(DiagnosticResult::new(None, checked_contract.diagnostics().clone()));
        };

        // A member that declares `T` where its trait member returns `T?` gives a call through the trait member the
        // value in the present state of a `T?`. A call through a refinement that restates the result as `T` takes the
        // value out of the `T?` of a member that promises it.
        let values = self.semantic_value_store()?;
        let is_nullable = |ty, target| *values.type_data(ty) == bray_symbols::TypeData::Nullable(target);
        let presented = is_nullable(key.result_type(), contract.result());
        let unwrapped = is_nullable(contract.result(), key.result_type());

        assert!(
            presented || unwrapped || contract.result() == key.result_type(),
            "checked constant invocation retains its selected result type for {target:?}"
        );

        let result_type = contract.result();

        let (template, span) = self.constant_invocation_template(target, cancellation)?;

        let body = template.value().as_ref();

        if matches!(target, bray_checker::ConstantCallTarget::Default(_, _))
            && body.is_some_and(|body| !body.behavior().execution().constant_eligible())
        {
            return Ok(DiagnosticResult::new(None, template.into_parts().1));
        }

        let contextual_self =
            self.constant_invocation_self_context(target, key.selected_implementation(), cancellation)?;

        let context = self
            .checker_context(cancellation)?
            .with_implementation_witnesses(key.implementation_witnesses().iter().copied())
            .with_contextual_self(contextual_self)?;

        let resolver = CompilationConstantTemplateResolver::new(self, cancellation)
            .with_implementation_witnesses(key.implementation_witnesses());

        let request = ConstantCallRequest::new(
            target.clone(),
            key.selected_implementation(),
            key.arguments().iter().copied(),
            result_type,
            key.limits(),
        )
        .with_implementation_witnesses(key.implementation_witnesses().iter().copied())
        .with_observation(key.is_observation())
        .with_checked_caller(key.has_checked_caller())
        .with_memory(key.memory());

        let evaluated = checker_result(evaluate_constant_call(
            &context,
            body,
            &request,
            &resolver,
            span,
            contract.requirements(),
            || match target {
                bray_checker::ConstantCallTarget::Declaration(callable) => {
                    match self.compiler_known_constant_call(*callable, &request, cancellation) {
                        Ok(result) => bray_checker::CheckerOutcome::Complete(result),
                        Err(error) => bray_checker::CheckerOutcome::UpstreamFailure(error),
                    }
                }
                _ => bray_checker::CheckerOutcome::without_diagnostics(None),
            },
        ))?;

        // A predicate that fails for every argument has its error where it is written, so its calls add none.
        if evaluated.diagnostics().has_errors()
            && let bray_checker::ConstantCallTarget::Predicate(predicate) = target
            && let Some(definition) = self.predicate_definition_key(predicate.definition())?
            && let Some(errors) = self.condition_unit_errors(&definition, cancellation)?
        {
            return Ok(DiagnosticResult::new(None, errors));
        }

        let received = |value| -> Result<_, FactQueryError> {
            if presented {
                return Ok(values.intern_constant_value(bray_symbols::ConstantValueData::new(
                    key.result_type(),
                    bray_symbols::ConstantValueKind::NullablePresent(value),
                ))?);
            }

            if !unwrapped {
                return Ok(value);
            }

            match values.constant_value_data(value).kind() {
                bray_symbols::ConstantValueKind::NullablePresent(value) => Ok(*value),
                bray_symbols::ConstantValueKind::Error => Ok(values.intern_error_constant_value(key.result_type())?),
                kind => panic!("a member that promises a present result returns one: {kind:?}"),
            }
        };

        let evaluated_value = evaluated
            .value()
            .clone()
            .map(|call| received(call.value()).map(|value| call.with_value(value)))
            .transpose()?;

        Ok(DiagnosticResult::new(
            evaluated_value,
            DiagnosticBag::merged_all([
                checked_contract.diagnostics(),
                template.diagnostics(),
                evaluated.diagnostics(),
            ]),
        ))
    }

    /// Returns the template that a constant call of `target` evaluates, with the span that its
    /// evaluation diagnostics fall back to.
    fn constant_invocation_template(
        &self,
        target: &bray_checker::ConstantCallTarget,
        cancellation: &CancellationToken,
    ) -> Result<CodeTemplate, FactQueryError> {
        let binding = self.binding_context(cancellation)?;

        let template = match target {
            bray_checker::ConstantCallTarget::Declaration(callable) => {
                if let Some(key) = self.callable_body_key(callable.definition())? {
                    let body = self.constant_body_template(key.clone(), cancellation)?;

                    return Ok((template_result(body.result()), Some(key.source().span())));
                }

                let address = binding
                    .imported_semantic_address(callable.definition().symbol())
                    .map_err(binding_query_error)?;

                let Some(address) = address else {
                    return Ok((DiagnosticResult::without_diagnostics(None), None));
                };

                let signature = binding
                    .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
                        callable.definition().callable_symbol(),
                    ))
                    .map_err(binding_query_error)?;

                if !signature.value().has_body() {
                    let span = self
                        .dependency_interface_input(address.interface())
                        .and_then(crate::request::DependencyInterfaceInput::dependency_span);

                    return Ok((DiagnosticResult::new(None, signature.diagnostics().clone()), span));
                }

                return self.imported_constant_code(ImportedConstantCodeAddress::body(address), cancellation);
            }
            bray_checker::ConstantCallTarget::Code(code) => match self.constant_code_unit(code) {
                Some(unit) => template_result(self.constant_body_template(unit, cancellation)?.result()),
                None => {
                    let address = imported_code(&binding, code, InterfaceConstantCode::Nested(code.ordinal))?;

                    return self.imported_constant_code(address, cancellation);
                }
            },
            bray_checker::ConstantCallTarget::Default(provider, _) => {
                self.checked_default_template(*provider, cancellation)?
            }
            bray_checker::ConstantCallTarget::Predicate(predicate) => {
                self.constant_predicate_template(predicate.definition(), cancellation)?
            }
        };

        Ok((template, None))
    }

    /// Returns some constant code of another package, with the span that its evaluation diagnostics fall back to.
    pub(in crate::compilation) fn imported_constant_code(
        &self,
        address: ImportedConstantCodeAddress,
        cancellation: &CancellationToken,
    ) -> Result<CodeTemplate, FactQueryError> {
        let code = self.imported_constant_callable_body_with_cancellation(address, cancellation)?;

        let span = self
            .dependency_interface_input(address.declaration.interface())
            .and_then(crate::request::DependencyInterfaceInput::dependency_span);

        Ok((code.as_ref().clone().map(|code| code.map(|code| code.as_ref().clone())), span))
    }

    fn compiler_known_constant_call(
        &self,
        callable: bray_symbols::CallableInstanceData,
        request: &ConstantCallRequest,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<EvaluatedConstantCall>>, FactQueryError> {
        let (arguments, result_type, limits) = (request.arguments(), request.result_type(), request.limits());

        let context = self.checker_context(cancellation)?;

        let hook = context
            .implementation_hook(callable.definition().callable_symbol().into_any())
            .map_err(checker_constant_query_error)?;

        let Some(hook) = hook.filter(|hook| hook.is_available()) else {
            return Ok(DiagnosticResult::without_diagnostics(None));
        };

        if hook.hook().is_type_form_comparison() {
            return self.type_form_constant_call(callable, arguments, result_type, limits, cancellation);
        }

        if bray_bound_tree::MemoryLayoutQueryKind::for_implementation_hook(hook.hook()).is_some() {
            return checker_result(bray_checker::evaluate_constant_layout_intrinsic(
                &context,
                callable,
                hook.hook(),
                arguments,
                result_type,
                limits,
                |ty| self.constant_memory_layout(ty, cancellation).map_err(checker_call_query_error),
            ));
        }

        checker_result(bray_checker::evaluate_constant_intrinsic(
            &context,
            callable,
            hook.hook(),
            arguments,
            request.memory(),
            result_type,
            limits,
        ))
    }
}

fn checker_constant_query_error(error: CheckerQueryError) -> FactQueryError {
    error.into()
}
