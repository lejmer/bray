use super::super::support::{TemplateEvaluationFailure, constant_definition, recovery_value};
use crate::CheckerRequestContext;
use crate::constant::ConstantReferenceResolution;
use crate::constant::call::{ConstantCallRequest, ConstantCallResolution};
use crate::constant::diagnostic::{ConstantDiagnostic, ConstantLimitKind};
use bray_bound_tree::CheckedTemplateNodeId;
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, ConstantInstanceKey, ConstantValueId, ConstantValueKind,
    GenericSubstitutionId, ImplementationInstanceData, ImplementationSymbolId, TypeId,
};

use super::control::TemplateEvaluator;

impl<C> TemplateEvaluator<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn evaluate_declaration(
        &mut self,
        symbol: AnySymbolId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        if let AnySymbolId::UnionVariant(variant) = symbol {
            return Ok(self.intern_value(ty, ConstantValueKind::union(variant, [])));
        }

        if CallableDefinitionId::try_new(symbol).is_some() || matches!(symbol, AnySymbolId::Static(_)) {
            return Err(TemplateEvaluationFailure::invalid_expression(
                bray_diagnostics::DiagnosticExpressionCategory::NameReference,
            ));
        }

        let Some(definition) = constant_definition(symbol) else {
            panic!("constant symbol {symbol:?} must have a constant definition");
        };

        let instance = ConstantInstanceKey::new(
            definition,
            self.substitution.expect("declaration nodes retain their generic environment"),
            self.selected_implementation,
        );

        let result = self
            .resolver
            .resolve_constant(instance, self.budget.remaining_limits(self.limits))
            .map_err(|error| self.record_query_failure(error))?;

        self.diagnostics = self.diagnostics.merged(result.diagnostics());

        let value = match result.value() {
            ConstantReferenceResolution::Value(value) => *value,
            ConstantReferenceResolution::Evaluated(result) => {
                self.budget
                    .try_charge_usage(result.usage())
                    .map_err(TemplateEvaluationFailure::Diagnostic)?;

                result.value()
            }
            ConstantReferenceResolution::Term(term) => self.evaluate_term(*term, ty)?,
            ConstantReferenceResolution::Cycle { definition } => {
                return Err(TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::Cycle {
                    definition: *definition,
                }));
            }
            ConstantReferenceResolution::Invalid => {
                panic!("constant {symbol:?} must have a valid reference resolution");
            }
        };

        let data = self.context.semantic_values().constant_value_data(value);

        if data.ty() != ty {
            panic!("constant {symbol:?} must produce type {ty:?}, actual: {data:?}");
        }

        Ok(value)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "template calls retain their callable identity, substitution and staged argument ordinals"
    )]
    pub(super) fn evaluate_call(
        &mut self,
        owner: CheckedTemplateNodeId,
        state_inputs: Option<&[u32]>,
        symbol: AnySymbolId,
        substitution: GenericSubstitutionId,
        arguments: &[CheckedTemplateNodeId],
        ordinals: &[u32],
        dispatch: Option<&bray_bound_tree::CheckedTemplateDispatch>,
        saved_witnesses: &[(AnySymbolId, GenericSubstitutionId)],
        result_type: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let evaluated = self.evaluate_nodes(arguments)?;
        let mut ordered = ordinals.iter().copied().zip(evaluated).collect::<Vec<_>>();

        ordered.sort_by_key(|(ordinal, _)| *ordinal);

        let arguments = ordered.into_iter().map(|(_, value)| value).collect::<Vec<_>>();

        let substitution = self.substitute_arguments(substitution);

        let implementation = match dispatch {
            None => None,
            Some(bray_bound_tree::CheckedTemplateDispatch::Implementation(declaration, substitution)) => {
                Some((*declaration, *substitution))
            }
            Some(bray_bound_tree::CheckedTemplateDispatch::Requirement(_)) => None,
        };

        let implementation = implementation
            .map(|(declaration, substitution)| self.instantiate_implementation(declaration, substitution));

        let witnesses = saved_witnesses
            .iter()
            .map(|(declaration, substitution)| self.instantiate_implementation(*declaration, *substitution))
            .chain(self.implementation_witnesses.iter().copied())
            .collect::<Vec<_>>();

        let limits = self.budget.remaining_limits(self.limits);

        let Some(limits) = limits.nested_call() else {
            return Err(TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::limit(
                ConstantLimitKind::EvaluationSteps,
                1,
                0,
            )));
        };

        let requirement = self.instantiate_dispatch_requirement(dispatch)?;

        if let Some(predicate) = bray_symbols::PredicateDefinitionSymbolId::try_from_any(symbol) {
            assert!(
                implementation.is_none() && requirement.is_none(),
                "checked predicate invocation {predicate:?} has no dispatched implementation"
            );

            let request = ConstantCallRequest::new(
                crate::ConstantCallTarget::Predicate(bray_symbols::PredicateInstanceData::new(predicate, substitution)),
                None,
                arguments,
                result_type,
                limits,
            )
            .with_implementation_witnesses(witnesses);

            return self.resolve_call(&request, result_type);
        }

        if let Some(provider) = bray_symbols::DefaultValueProvider::try_from_symbol(symbol) {
            let implementation = match (implementation, requirement) {
                (Some(witness), _) => Some(witness),
                (None, Some(requirement)) => Some(self.select_implementation(requirement, &witnesses)?),
                (None, None) => None,
            };

            let request = ConstantCallRequest::new(
                crate::ConstantCallTarget::Default(provider, substitution),
                implementation,
                arguments,
                result_type,
                limits,
            )
            .with_implementation_witnesses(witnesses);

            return self.resolve_call(&request, result_type);
        }

        let callable = CallableDefinitionId::try_new(symbol)
            .expect("checked non-default constant invocation retains its callable");

        let mut callable = CallableInstanceData::new(callable, substitution);
        let mut implementation = implementation;

        if let Some(requirement) = requirement {
            let (selected, witness) = self.select_callable(callable, requirement, &witnesses)?;

            callable = selected;
            implementation = Some(witness);
        }

        let request = ConstantCallRequest::new(
            crate::ConstantCallTarget::Declaration(callable),
            implementation,
            arguments,
            result_type,
            limits,
        );

        let request = request
            .with_implementation_witnesses(witnesses)
            .with_observation(state_inputs.is_some())
            .with_checked_caller(self.template().kind().is_body());

        self.resolve_call_outputs(&request, result_type, Some((owner, state_inputs.unwrap_or(&[]))))
    }

    /// Returns the implementation that a type and a trait select.
    pub(in crate::constant::template::evaluation) fn select_implementation(
        &mut self,
        requirement: bray_symbols::ImplementationRequirementKey,
        witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> Result<bray_symbols::ImplementationInstanceId, TemplateEvaluationFailure> {
        let selection = self
            .context
            .implementation_selection(requirement, witnesses)
            .map_err(|error| self.record_query_failure(error))?;

        self.diagnostics.extend(selection.diagnostics().iter().cloned());

        if self.diagnostics.has_errors() {
            return Err(TemplateEvaluationFailure::Diagnosed);
        }

        let bray_symbols::ImplementationSelection::Selected(witness) = selection.value() else {
            panic!("an admitted call has an implementation: {requirement:?}");
        };

        Ok(*witness)
    }

    /// Returns the function of the implementation that a type and a trait select, with that implementation.
    pub(in crate::constant::template::evaluation) fn select_callable(
        &mut self,
        callable: CallableInstanceData,
        requirement: bray_symbols::ImplementationRequirementKey,
        witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> Result<(CallableInstanceData, bray_symbols::ImplementationInstanceId), TemplateEvaluationFailure> {
        let declared = self
            .context
            .semantic_values()
            .intern_callable_instance(callable)
            .expect("checked abstract invocation retains valid arguments");

        let (callable, _, witness) = self
            .context
            .witness_callable(declared, requirement, witnesses)
            .map_err(|error| self.record_query_failure(error))?
            .expect("admitted concrete call retains its selected implementation");

        Ok((callable, witness))
    }

    fn instantiate_dispatch_requirement(
        &mut self,
        dispatch: Option<&bray_bound_tree::CheckedTemplateDispatch>,
    ) -> Result<Option<bray_symbols::ImplementationRequirementKey>, TemplateEvaluationFailure> {
        let Some(requirement) = dispatch.and_then(bray_bound_tree::CheckedTemplateDispatch::requirement) else {
            return Ok(None);
        };

        let subject = self.instantiate_type(requirement.subject())?;
        let values = self.context.semantic_values();
        let application = values.trait_application_data(requirement.trait_application());
        let substitution = self.substitute_arguments(application.substitution());

        let application = values
            .intern_trait_application(bray_symbols::TraitApplicationData::new(application.definition(), substitution))
            .expect("checked trait arguments retain their owner");

        Ok(Some(bray_symbols::ImplementationRequirementKey::new(subject, application)))
    }

    fn instantiate_implementation(
        &self,
        declaration: AnySymbolId,
        substitution: GenericSubstitutionId,
    ) -> bray_symbols::ImplementationInstanceId {
        let definition = ImplementationSymbolId::try_from_any(declaration)
            .unwrap_or_else(|| panic!("checked dispatch selects an implementation: {declaration:?}"));

        let substitution = self.substitute_arguments(substitution);

        self.context
            .semantic_values()
            .intern_implementation_instance(ImplementationInstanceData::new(definition, substitution))
            .expect("checked implementation retains valid arguments")
    }

    pub(in crate::constant::template::evaluation) fn resolve_call(
        &mut self,
        request: &ConstantCallRequest,
        result_type: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        self.resolve_call_outputs(request, result_type, None)
    }

    pub(super) fn resolve_call_outputs(
        &mut self,
        request: &ConstantCallRequest,
        result_type: TypeId,
        outputs: Option<(CheckedTemplateNodeId, &[u32])>,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let resolution = self
            .resolver
            .resolve(request)
            .map_err(|error| self.record_query_failure(error))?;

        match resolution {
            ConstantCallResolution::Evaluated(result) => {
                self.budget
                    .try_charge_usage(result.value().usage())
                    .map_err(TemplateEvaluationFailure::Diagnostic)?;

                self.diagnostics = self.diagnostics.merged(result.diagnostics());

                // A call that failed has no final state for its inputs.
                if result.diagnostics().has_errors() {
                    return Err(TemplateEvaluationFailure::Diagnosed);
                }

                if let Some((owner, ordinals)) = outputs {
                    let mut states = vec![None; request.arguments().len()];

                    for ordinal in ordinals {
                        states[usize::try_from(*ordinal).expect("checked state ordinal fits host")] = Some(
                            result
                                .value()
                                .states()
                                .iter()
                                .find_map(|(input, state)| (input == ordinal).then_some(*state))
                                .expect("checked call retains every mutable formal result"),
                        );
                    }

                    self.outputs.insert(owner, states);
                }

                Ok(result.value().value())
            }
            ConstantCallResolution::Cycle => Err(TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::Cycle {
                definition: None,
            })),
            ConstantCallResolution::Ineligible(diagnostics) => {
                if diagnostics.has_errors() {
                    self.diagnostics = self.diagnostics.merged(&diagnostics);

                    return Ok(recovery_value(self.context.semantic_values(), result_type));
                }

                // A valid const callable can receive a static address whose contents are
                // unavailable during evaluation. The declaration alone does not supply that data.
                Err(TemplateEvaluationFailure::invalid_expression(
                    bray_diagnostics::DiagnosticExpressionCategory::Call,
                ))
            }
        }
    }
}
