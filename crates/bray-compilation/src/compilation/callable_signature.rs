use super::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_checker::{resolve_callable_signature_template, resolve_type_expression_template};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableInstanceData, CallableSignatureQuery, ImplementationSubjectQuery, SymbolQueryRequest, TypeData, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

impl Compilation {
    pub(in crate::compilation) fn inherited_callable_substitution(
        &self,
        binding: &CompilationBindingContext<'_>,
        instance: CallableInstanceData,
    ) -> Result<bray_diagnostics::DiagnosticResult<Option<bray_symbols::GenericSubstitutionId>>, FactQueryError> {
        let values = binding.semantic_values();

        let owner = binding
            .containing_symbol(instance.definition().symbol())
            .map_err(binding_query_error)?;

        let Some(bray_symbols::AnySymbolId::InherentImplementation(implementation)) = owner else {
            return Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(Some(
                instance.substitution(),
            )));
        };

        let mut diagnostics = DiagnosticBag::new();

        let pattern = self.resolve_implementation_self_type(binding, implementation.into(), &mut diagnostics)?;

        let data = values.type_data(pattern);

        let bray_symbols::TypeData::Named { definition, .. } = data else {
            return Ok(bray_diagnostics::DiagnosticResult::new(
                Some(instance.substitution()),
                diagnostics,
            ));
        };

        let named_owner =
            bray_symbols::GenericOwnerId::try_new(definition.into_any()).expect("named type is a generic owner");

        let named = binding
            .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::GenericDeclarationTemplateQuery>::new(
                named_owner,
            ))
            .map_err(binding_query_error)?;

        diagnostics.add_range(named.diagnostics().iter().cloned());

        let incoming = values.generic_substitution_data(instance.substitution());

        if !incoming
            .bindings()
            .iter()
            .any(|binding| named.value().parameters().contains(&binding.parameter()))
        {
            return Ok(bray_diagnostics::DiagnosticResult::new(
                Some(instance.substitution()),
                diagnostics,
            ));
        }

        let implementation_owner = bray_symbols::GenericOwnerId::try_new(implementation.into())
            .expect("inherent implementation is a generic owner");

        let generic = binding
            .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::GenericDeclarationTemplateQuery>::new(
                implementation_owner,
            ))
            .map_err(binding_query_error)?;

        diagnostics.add_range(generic.diagnostics().iter().cloned());

        if incoming
            .bindings()
            .iter()
            .any(|binding| generic.value().parameters().contains(&binding.parameter()))
        {
            return Ok(bray_diagnostics::DiagnosticResult::new(
                Some(instance.substitution()),
                diagnostics,
            ));
        }

        let open = super::substitution::identity_substitution(values, named_owner, named.value().parameters())?;

        let actual = values
            .intern_type(bray_symbols::TypeData::Named { definition: *definition, substitution: open })
            .map_err(FactQueryError::SemanticValueStore)?;

        let actual = values
            .substitute_type(actual, instance.substitution())
            .map_err(FactQueryError::SemanticValueStore)?;

        let matched = super::implementation::match_implementation_subject(
            implementation.into(),
            generic.value().parameters(),
            pattern,
            actual,
            values,
        )
        .map_err(|error| super::implementation::implementation_match_query_error(implementation.into(), error))?;

        let substitution = matched
            .map(|matched| {
                super::substitution::substitution_for_owner(
                    values,
                    instance.definition().symbol(),
                    [instance.substitution(), matched],
                )
            })
            .transpose()?;

        Ok(bray_diagnostics::DiagnosticResult::new(substitution, diagnostics))
    }

    pub(in crate::compilation) fn resolve_implementation_self_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        implementation: bray_symbols::ImplementationSymbolId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<TypeId, FactQueryError> {
        let subject = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationSubjectQuery>::new(implementation))
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(subject.diagnostics());

        let checked = self.checked_constant_terms_for_templates_with_cancellation(
            [subject.value().ty()],
            binding_context.cancellation(),
        )?;

        *diagnostics = diagnostics.merged(checked.diagnostics());

        resolve_type_expression_template(binding_context.semantic_values(), subject.value().ty(), checked.value())
            .ok_or_else(|| {
                SemanticQueryFailure::contract(
                    SemanticQueryContext::Symbol(implementation.into_any()),
                    SemanticQueryViolation::Unsupported(SemanticDataKind::Type),
                )
                .into()
            })
    }

    pub(in crate::compilation) fn resolve_callable_instance_signature(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        instance: CallableInstanceData,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<bray_symbols::CallableSignature>, FactQueryError> {
        let Some(signature) = self.resolve_callable_signature_types(
            binding_context,
            instance,
            &super::checker::CompilationCheckerContext::new(*binding_context),
            diagnostics,
        )?
        else {
            return Ok(None);
        };

        let callable = instance.definition().callable_symbol();

        let predicates = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallablePredicateContractsQuery>::new(
                callable,
            ))
            .map_err(binding_query_error)?;

        diagnostics.add_range(predicates.diagnostics().iter().cloned());

        let values = binding_context.semantic_values();

        let (guarded, properties) = self.holding_static_promises(binding_context, instance)?;

        let mut signature = if guarded.is_empty() {
            signature.with_predicate_contracts(values, predicates.value(), instance.substitution())
        } else {
            let clauses = predicates.value().iter().cloned().chain(guarded).collect::<Vec<_>>();

            signature.with_predicate_contracts(values, &clauses, instance.substitution())
        }
        .map_err(FactQueryError::from)?;

        if !properties.is_empty() {
            let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
                panic!("a checked callable signature has a callable type");
            };

            let mut promised = callable.phase_behaviors().body().execution_properties().to_vec();

            promised.extend(properties);

            signature = signature
                .with_body_execution_properties(values, promised)
                .map_err(FactQueryError::from)?;
        }

        bray_checker::normalize_numeric_requirements(
            &super::checker::CompilationCheckerContext::new(*binding_context),
            signature,
        )
        .map(Some)
        .map_err(FactQueryError::from)
    }

    /// Returns the promises of the `when(...)` groups of a declaration whose static guards hold for an instance: the
    /// group's `ensures` clauses, and the properties of its `executes` clauses that no runtime guard limits.
    fn holding_static_promises(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        instance: CallableInstanceData,
    ) -> Result<(Vec<bray_symbols::CallableContractClause>, Vec<bray_symbols::ExecutionProperty>), FactQueryError> {
        let mut clauses = Vec::new();
        let mut properties = Vec::new();

        let Some((declared, groups)) = self.holding_static_groups(binding_context, instance)? else {
            return Ok((clauses, properties));
        };

        let callable = instance.definition().callable_symbol();

        for group in groups {
            // The check of the declaration reports what is wrong with the group's clauses.
            let guarded = crate::compilation::binder::static_group_predicate_clauses(binding_context, callable, group)
                .map_err(binding_query_error)?;

            clauses.extend(guarded.into_parts().0);

            properties.extend(
                declared
                    .static_domains()
                    .iter()
                    .filter(|domain| domain.guards.is_empty() && domain.static_guards.last() == Some(&group))
                    .flat_map(|domain| domain.properties.iter().map(|property| property.property)),
            );
        }

        Ok((clauses, properties))
    }

    /// Returns the execution declaration of a callable in source with `when(...)` groups that have static guards, and
    /// the groups whose static guards, with those of the groups around them, hold for an instance.
    pub(in crate::compilation) fn holding_static_groups(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        instance: CallableInstanceData,
    ) -> Result<Option<(bray_checker::ExecutionDeclaration, Vec<bray_declarations::SyntaxAnchor>)>, FactQueryError>
    {
        let symbol = instance.definition().symbol();

        // The guards of a built-in declaration are decided where its promises are.
        if self.symbol_graph()?.symbol_origin(symbol) != Some(bray_symbols::SymbolOrigin::Source) {
            return Ok(None);
        }

        let Some(owner) = self.execution_contract_owner(symbol)? else {
            return Ok(None);
        };

        let declared = self.execution_declaration(owner.source().syntax())?;

        if declared.value().static_domains().is_empty() {
            return Ok(None);
        }

        let mut groups = Vec::new();

        for chain in
            crate::compilation::binder::static_guard_groups(binding_context, instance.definition().callable_symbol())
                .map_err(binding_query_error)?
        {
            let mut holds = true;

            for &(_, subject, application) in &chain {
                holds = holds
                    && self.resolved_trait_condition_holds(
                        subject,
                        application,
                        instance.substitution(),
                        binding_context.cancellation(),
                    )?;
            }

            if holds {
                groups.push(chain.last().expect("a guarded group is on its own way").0);
            }
        }

        Ok(Some((declared.into_parts().0, groups)))
    }

    pub(in crate::compilation) fn resolve_callable_signature_types(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        instance: CallableInstanceData,
        checker: &super::checker::CompilationCheckerContext<'_>,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<bray_symbols::CallableSignature>, FactQueryError> {
        let result = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
                instance.definition().callable_symbol(),
            ))
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(result.diagnostics());

        let checked = self.checked_constant_terms_for_templates_with_cancellation(
            [result.value().callable_type(), result.value().result()],
            binding_context.cancellation(),
        )?;

        *diagnostics = diagnostics.merged(checked.diagnostics());

        let signature = resolve_callable_signature_template(
            binding_context.semantic_values(),
            result.value(),
            instance.substitution(),
            checked.value(),
        );

        let Some(signature) = signature else {
            return Ok(None);
        };

        let signature =
            bray_checker::normalize_callable_signature(checker, signature, Some(instance.substitution()), diagnostics)
                .map_err(FactQueryError::from)?;

        let TypeData::Callable(callable) = binding_context.semantic_values().type_data(signature.callable_type())
        else {
            panic!("a callable signature has a callable type");
        };

        // A built-in comparison of a type form promises only what its part promises.
        let declared = callable.phase_behaviors().body().execution_properties();

        let Some(kept) = self.type_form_promises(binding_context, instance, declared)? else {
            return Ok(Some(signature));
        };

        signature
            .with_body_execution_properties(binding_context.semantic_values(), kept)
            .map(Some)
            .map_err(FactQueryError::SemanticValueStore)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::compilation;

    #[test]
    fn callable_conversion_keeps_borrow_authority_and_local_owned_binding_mutability() {
        use bray_diagnostics::DiagnosticKind;

        for (source_mode, target_mode, source_type, target_type, body, failure) in [
            ("mut ", "", "i32", "i32", "value += 1; return value;", None),
            ("", "mut ", "i32", "i32", "return value;", None),
            (
                "",
                "mut ",
                "i32",
                "i32",
                "value += 1; return value;",
                Some(DiagnosticKind::CheckingMissingMutationAuthority),
            ),
            (
                "",
                "",
                "&mut Counter",
                "&Counter",
                "value.value += 1; return value.value;",
                Some(DiagnosticKind::CheckingIncompatibleExpressionType),
            ),
        ] {
            let source = format!(
                r#"
                module app;

                struct Counter
                {{
                    mut value: i32;
                }}

                callable Action = func(pos {target_mode}value: {target_type}) -> i32;

                func supplied(pos {source_mode}value: {source_type}) -> i32
                {{
                    {body}
                }}

                func select() -> Action
                {{
                    let action: Action = supplied;
                    return action;
                }}
            "#
            );

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert_eq!(!diagnostics.has_errors(), failure.is_none(), "{source}: {diagnostics:#?}");

            if let Some(kind) = failure {
                bray_testing::assert_goal_state_diagnostic_kind(diagnostics, kind);
            }
        }
    }

    #[test]
    fn inherent_constructor_self_resolves_with_its_generic_subject() {
        for (subject, construct_result, call, caller_result) in [
            ("Value", "Self", "Value(true)", "Value"),
            ("Value<T>", "Self", "Value<bool>(true)", "Value<bool>"),
            (
                "Value<T>",
                "Result<Self, bool>",
                "Value<bool>(true)",
                "Result<Value<bool>, bool>",
            ),
        ] {
            let field = if subject == "Value" {
                "bool"
            } else {
                "T"
            };

            let result = if construct_result == "Self" {
                "value"
            } else {
                "Ok(value)"
            };

            let source = format!(
                r#"
                module app;
                struct {subject} {{ byte: {field}; }}
                impl {subject}
                {{
                    construct(pos byte: {field}) -> {construct_result}
                    {{
                        let value: {subject} = {{ byte = byte }};
                        return {result};
                    }}
                }}
                func caller() -> {caller_result} {{ return {call}; }}
            "#
            );

            let compilation = compilation(&source);

            assert!(
                compilation.check_diagnostics().is_empty(),
                "{source}: {:?}",
                compilation.check_diagnostics()
            );
        }
    }

    #[test]
    fn callable_conversions_forget_but_cannot_invent_execution_properties() {
        for (source_contract, target_contract, valid) in [
            ("executes(total)", "", true),
            ("", "executes(total)", false),
        ] {
            let source = r#"
                module app;

                callable Source = func() -> bool SOURCE;
                callable Target = func() -> bool TARGET;

                func convert(pos action: Source) -> Target
                {
                    return action as Target;
                }
            "#
            .replace("SOURCE", source_contract)
            .replace("TARGET", target_contract);

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }

    #[test]
    fn named_callable_references_require_the_promised_source_contract() {
        for (properties, valid) in [("executes(total)", true), ("", false)] {
            let source = r#"
                module app;

                callable Action = func() -> bool executes(total);

                func supplied() -> bool PROPERTIES
                {
                    return true;
                }

                func root() -> bool
                {
                    let action: Action = supplied;
                    return action();
                }
            "#
            .replace("PROPERTIES", properties);

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }

    #[test]
    fn indirect_calls_rely_on_the_execution_promises_of_the_callable_type() {
        for (supplied, promised, valid) in [
            ("executes(pure)", "pure", true),
            ("", "pure", false),
            ("executes(total)", "total", true),
        ] {
            let source = r#"
                module app;
                callable Action = func() -> bool SUPPLIED;
                func root(pos action: Action) -> bool executes(PROMISED)
                {
                    return action();
                }
            "#
            .replace("SUPPLIED", supplied)
            .replace("PROMISED", promised);

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }

    #[test]
    fn generic_callable_substitution_retains_execution_properties() {
        let compilation = compilation(
            r#"
            module app;

            callable Action<T> = func(pos value: T) -> T executes(total);
            callable Plain<T> = func(pos value: T) -> T;

            func root(pos action: Action<bool>) -> bool
            {
                let erased = action as Plain<bool>;
                return erased(true);
            }
        "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }

    #[test]
    fn members_for_one_type_argument_are_not_available_for_others() {
        let make = "static func make(pos value: u32) -> u32 { return value; }";
        let construct = "construct(pos value: u32) -> Self { return { value = value }; }";
        let get = "func get() -> u32 { return self.value; }";

        for (member, call, available) in [
            (make, "Owner<u32>.make(1)", true),
            (make, "Owner<bool>.make(1)", false),
            (make, "Owner.make(1)", false),
            (construct, "Owner<u32>(1)", true),
            (construct, "Owner<bool>(1)", false),
            (construct, "Owner(1)", false),
            (get, "number.get()", true),
            (get, "flag.get()", false),
        ] {
            let source = format!(
                "module app;
struct Owner<T> {{ value: u32; }}
impl Owner<u32> {{ {member} }}
func f(number: &Owner<u32>, flag: &Owner<bool>) {{ let result = {call}; }}"
            );

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), available, &source);
        }
    }
}
