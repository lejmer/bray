use super::super::support::{TemplateEvaluationFailure, constant_definition, recovery_value, template_index};
use crate::CheckerRequestContext;
use crate::constant::call::{ConstantCallRequest, ConstantCallResolution};
use crate::constant::diagnostic::{ConstantDiagnostic, ConstantLimitKind};
use crate::constant::memory::{self, ConstantMemory};
use bray_bound_tree::CheckedTemplateNodeId;
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, CallableDefinitionId, CallableInstanceData, ConstantCallable,
    ConstantInstanceKey, ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind, GenericSubstitutionId,
    ImplementationInstanceData, ImplementationSymbolId, TypeId,
};

use super::control::TemplateEvaluator;

impl<C> TemplateEvaluator<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    /// Evaluates a constant that code names. The declared type of a trait constant is `ty`.
    pub(super) fn evaluate_named_constant(
        &mut self,
        term: ConstantTermId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let value = self.evaluate_term(term, ty)?;

        match self.context.semantic_values().constant_term_data(term) {
            ConstantTermData::TraitConstant { .. }
            | ConstantTermData::DefinitionApplication {
                definition: AnyConstantDefinitionId::TraitMember(_) | AnyConstantDefinitionId::TraitFulfillment(_),
                ..
            } => self.fulfilled_value(value, ty),
            _ => Ok(value),
        }
    }

    /// Leaves out the value of a trait constant when an implementation gives it another type than the trait declares. The
    /// check of the implementation reports that.
    pub(super) fn fulfilled_value(
        &self,
        value: ConstantValueId,
        declared: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        if self.context.semantic_values().constant_value_data(value).ty() == declared {
            Ok(value)
        } else {
            Err(TemplateEvaluationFailure::Diagnosed)
        }
    }

    pub(super) fn evaluate_declaration(
        &mut self,
        symbol: AnySymbolId,
        substitution: Option<GenericSubstitutionId>,
        dispatch: Option<&bray_bound_tree::CheckedTemplateDispatch>,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        if let AnySymbolId::UnionVariant(variant) = symbol {
            return Ok(self.intern_value(ty, ConstantValueKind::union(variant, [])));
        }

        if let Some(definition) = CallableDefinitionId::try_new(symbol)
            && let Some(substitution) = substitution
        {
            let mut callable = CallableInstanceData::new(definition, self.substitute_arguments(substitution));

            let mut implementation = match dispatch {
                Some(bray_bound_tree::CheckedTemplateDispatch::Implementation(declaration, substitution)) => {
                    Some(self.instantiate_implementation(*declaration, *substitution))
                }
                _ => None,
            };

            if let Some(requirement) = self.instantiate_dispatch_requirement(dispatch)? {
                let witnesses = self.implementation_witnesses.to_vec();

                let (selected, witness) = self.select_callable(callable, requirement, &witnesses)?;

                callable = selected;
                implementation = Some(witness);
            }

            // Only a body that the trait has needs the implementation. Any other function is one value, however a path
            // selects it.
            let implementation = implementation
                .filter(|_| matches!(callable.definition().symbol(), AnySymbolId::TraitCallableMember(_)));

            let callable = self
                .context
                .semantic_values()
                .intern_callable_instance(callable)
                .expect("a checked callable value has valid generic arguments");

            let value = ConstantCallable::Declaration { callable, implementation };

            return Ok(self.intern_value(ty, ConstantValueKind::Callable(value)));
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

        let call_depth = self.nested_limits()?.call_depth();

        let result = self
            .resolver
            .resolve_constant(instance, call_depth)
            .map_err(|error| self.record_query_failure(error))?;

        let value = super::super::term::evaluate_reference_result(self, None, result, ty)?;

        if matches!(definition, AnyConstantDefinitionId::TraitMember(_)) {
            return self.fulfilled_value(value, ty);
        }

        let data = self.context.semantic_values().constant_value_data(value);

        assert_eq!(data.ty(), ty, "constant {symbol:?} must produce its type, actual: {data:?}");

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
        memory: Option<CheckedTemplateNodeId>,
        symbol: AnySymbolId,
        substitution: GenericSubstitutionId,
        arguments: &[CheckedTemplateNodeId],
        ordinals: &[u32],
        dispatch: Option<&bray_bound_tree::CheckedTemplateDispatch>,
        saved_witnesses: &[(AnySymbolId, GenericSubstitutionId)],
        result_type: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let mut arguments = self.evaluate_arguments(arguments, ordinals)?;
        let memory = self.call_memory(owner, state_inputs.unwrap_or(&[]), memory, &mut arguments)?;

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

        let limits = self.nested_limits()?;
        let requirement = self.instantiate_dispatch_requirement(dispatch)?;

        // Predicates and default values observe the values that mutable borrows lead to.
        let observed = |arguments: Vec<ConstantValueId>| match memory {
            Some(memory) => {
                let memory = ConstantMemory::new(self.context.semantic_values(), memory);

                arguments.into_iter().map(|argument| memory.observed(argument)).collect()
            }
            None => arguments,
        };

        if let Some(predicate) = bray_symbols::PredicateDefinitionSymbolId::try_from_any(symbol) {
            let predicate =
                bray_symbols::PredicateInstanceData::new(predicate, substitution).with_requirement(requirement);

            let Some((predicate, implementation)) = self.select_predicate(predicate, &witnesses)? else {
                return Ok(recovery_value(self.context.semantic_values(), result_type));
            };

            let request = ConstantCallRequest::new(
                crate::ConstantCallTarget::Predicate(predicate),
                implementation,
                observed(arguments),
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
                observed(arguments),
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
            .with_checked_caller(self.template().is_checked_body())
            .with_memory(memory);

        let (value, after) = self.resolve_call_with_memory(&request, result_type)?;

        let Some(after) = after else {
            return Ok(value);
        };

        let Some(inputs) = state_inputs.filter(|inputs| !inputs.is_empty()) else {
            self.outputs.insert(owner, vec![Some(after)]);

            return Ok(value);
        };

        let memory = ConstantMemory::new(self.context.semantic_values(), after);
        let value = memory.observed(value);

        let states = self
            .outputs
            .get_mut(&owner)
            .expect("a call has a state for each of its arguments");

        for (input, state) in inputs.iter().zip(memory.variables()) {
            states[template_index(*input)] = Some(*state);
        }

        Ok(value)
    }

    /// Calls the function that a callable value stands for.
    pub(super) fn evaluate_value_call(
        &mut self,
        owner: CheckedTemplateNodeId,
        callee: CheckedTemplateNodeId,
        arguments: &[CheckedTemplateNodeId],
        ordinals: &[u32],
        memory: Option<CheckedTemplateNodeId>,
        result_type: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let values = self.context.semantic_values();
        let callee = self.evaluate_node(callee)?;
        let mut arguments = self.evaluate_arguments(arguments, ordinals)?;
        let memory = self.call_memory(owner, &[], memory, &mut arguments)?;

        let (target, implementation) = match values.constant_value_data(callee).kind() {
            ConstantValueKind::Callable(ConstantCallable::Declaration { callable, implementation }) => (
                crate::ConstantCallTarget::Declaration(*values.callable_instance_data(*callable)),
                *implementation,
            ),
            ConstantValueKind::Callable(ConstantCallable::Code(lambda)) => {
                (crate::ConstantCallTarget::Code(*lambda), None)
            }
            ConstantValueKind::Error => return Ok(recovery_value(values, result_type)),
            kind => panic!("a checked callee has a callable value: {kind:?}"),
        };

        let request = ConstantCallRequest::new(target, implementation, arguments, result_type, self.nested_limits()?)
            .with_implementation_witnesses(self.implementation_witnesses.iter().copied())
            .with_checked_caller(self.template().is_checked_body())
            .with_memory(memory);

        let (value, after) = self.resolve_call_with_memory(&request, result_type)?;

        if let Some(after) = after {
            self.outputs.insert(owner, vec![Some(after)]);
        }

        Ok(value)
    }

    /// Returns the arguments of a call in the order of the parameters.
    fn evaluate_arguments(
        &mut self,
        arguments: &[CheckedTemplateNodeId],
        ordinals: &[u32],
    ) -> Result<Vec<ConstantValueId>, TemplateEvaluationFailure> {
        let evaluated = self.evaluate_nodes(arguments)?;
        let mut ordered = ordinals.iter().copied().zip(evaluated).collect::<Vec<_>>();

        ordered.sort_by_key(|(ordinal, _)| *ordinal);

        Ok(ordered.into_iter().map(|(_, value)| value).collect())
    }

    /// Returns the limits of a call or a constant that this evaluation needs.
    pub(in crate::constant::template::evaluation) fn nested_limits(
        &self,
    ) -> Result<crate::ConstantEvaluationLimits, TemplateEvaluationFailure> {
        self.budget.remaining_limits(self.limits).nested_call().ok_or_else(|| {
            TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::limit(ConstantLimitKind::EvaluationSteps, 1, 0))
        })
    }

    /// Returns the variables that a call can change through its arguments, and records their values as the outputs of
    /// the call, in case it changes nothing.
    ///
    /// A template that only observes values has no variables. The inputs that such a call changes get their own.
    fn call_memory(
        &mut self,
        owner: CheckedTemplateNodeId,
        state_inputs: &[u32],
        memory: Option<CheckedTemplateNodeId>,
        arguments: &mut [ConstantValueId],
    ) -> Result<Option<ConstantValueId>, TemplateEvaluationFailure> {
        if let Some(memory) = memory {
            let memory = self.evaluate_node(memory)?;
            let values = self.context.semantic_values();

            self.outputs.insert(owner, vec![Some(memory)]);

            return Ok(arguments
                .iter()
                .any(|argument| memory::contains_place(values, *argument))
                .then_some(memory));
        }

        if state_inputs.is_empty() {
            return Ok(None);
        }

        let values = self.context.semantic_values();
        let mut states = vec![None; arguments.len()];
        let mut variables = Vec::with_capacity(state_inputs.len());

        for (cell, input) in state_inputs.iter().enumerate() {
            let input = template_index(*input);
            let value = values.observed_constant_value(arguments[input]);
            let ty = memory::mutable_borrow_of(values, values.constant_value_data(value).ty());

            states[input] = Some(value);
            variables.push(value);
            arguments[input] = memory::variable_place(values, ty, cell);
        }

        self.outputs.insert(owner, states);

        Ok(Some(ConstantMemory::of(values, variables).id()))
    }

    /// Returns the implementation that a type and a trait select.
    pub(in crate::constant::template::evaluation) fn select_implementation(
        &mut self,
        requirement: bray_symbols::ImplementationRequirementKey,
        witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> Result<bray_symbols::ImplementationInstanceId, TemplateEvaluationFailure> {
        let refined = self
            .context
            .refined_trait_application(requirement.trait_application())
            .map_err(|error| self.record_query_failure(error))?;

        // Nothing implements a refinement itself.
        let requirement = match refined {
            Some(refined) => bray_symbols::ImplementationRequirementKey::new(requirement.subject(), refined),
            None => requirement,
        };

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

    /// Returns the predicate that says what `predicate` means, with the implementation that selects it when it is a
    /// trait's predicate on a type. Returns `None` for an implementation that lacks it, which has its own diagnostics.
    pub(in crate::constant::template::evaluation) fn select_predicate(
        &mut self,
        predicate: bray_symbols::PredicateInstanceData,
        witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> Result<
        Option<(
            bray_symbols::PredicateInstanceData,
            Option<bray_symbols::ImplementationInstanceId>,
        )>,
        TemplateEvaluationFailure,
    > {
        let Some(requirement) = predicate.requirement() else {
            return Ok(Some((predicate, None)));
        };

        let implementation = self.select_implementation(requirement, witnesses)?;

        let selected = self
            .context
            .implemented_predicate(predicate, implementation)
            .map_err(|error| self.record_query_failure(error))?;

        Ok(selected.map(|predicate| (predicate, Some(implementation))))
    }

    /// Returns the function of the implementation that a type and a trait select, with that implementation. Fails for an
    /// implementation that lacks the function, which has its own diagnostics.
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

        let implementation = self.select_implementation(requirement, witnesses)?;

        let (callable, ..) = self
            .context
            .witness_callable(declared, requirement, witnesses)
            .map_err(|error| self.record_query_failure(error))?
            .ok_or(TemplateEvaluationFailure::Diagnosed)?;

        Ok((callable, implementation))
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
        self.resolve_call_with_memory(request, result_type).map(|(value, _)| value)
    }

    /// Evaluates a call. Also returns the variables of the callers after it, unless it can't change them.
    fn resolve_call_with_memory(
        &mut self,
        request: &ConstantCallRequest,
        result_type: TypeId,
    ) -> Result<(ConstantValueId, Option<ConstantValueId>), TemplateEvaluationFailure> {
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

                Ok((result.value().value(), result.value().memory()))
            }
            ConstantCallResolution::Cycle => Err(TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::Cycle {
                definition: None,
            })),
            ConstantCallResolution::Ineligible(diagnostics) => {
                if diagnostics.has_errors() {
                    self.diagnostics = self.diagnostics.merged(&diagnostics);

                    return Ok((recovery_value(self.context.semantic_values(), result_type), None));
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
