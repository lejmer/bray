use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CallableContractClause, CallableContractClauseKind, CallableContractSet, CallableContractsQuery,
    CallableExecution, CallableExecutionRequirement, CallablePhaseBehavior, CallablePredicateContractsQuery,
    CallableSignatureQuery, CallableSymbolId, CurrentRunCancellation, DependencyContractTemplateId,
    GenericConstraintsQuery, GenericOwnerId, SymbolQueryContract, SymbolQueryRequest, TrustedCapabilityRequirement,
    TypeData,
};

use super::super::binding::CompilationSymbolQueryEvaluator;
use super::super::cache::CompilationSymbolSemantics;
use super::super::declaration_body::extend_dependency_contract_with_statics;
use super::super::surface::with_declaration_root;
use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext, semantic_contract_binding_error as binding_contract,
    symbol_query_contract_binding_error as query_contract,
};
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation};
use crate::fact::SymbolQueryCache;

use super::capability::{bind_trusted_capability_clauses, validate_trusted_capabilities};
use super::predicate::{ContractClauseSyntax, bind_declared_execution_requirements, direct_contract_clauses};

impl CompilationSymbolQueryEvaluator<CallableContractsQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<CallableContractsQuery> {
        &self.callable_contracts
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<CallableContractsQuery>,
    ) -> BindingQueryResult<DiagnosticResult<<CallableContractsQuery as SymbolQueryContract>::Value>> {
        bind_callable_contracts(context, request.owner())
    }
}

fn bind_callable_contracts(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<DiagnosticResult<<CallableContractsQuery as SymbolQueryContract>::Value>> {
    if let Some(address) = context.imported_semantic_address(owner.into_any())? {
        let contracts = super::super::imported::imported_callable_contracts(context, address)?;
        let rejection = super::super::imported::target_mismatch(context, owner.into_any(), address)?;

        let (contracts, diagnostics) = contracts.into_parts();

        // The contract set query is cached per callable and every checked call reads it,
        // so the callable's target facts are checked once here.
        return Ok(DiagnosticResult::new(contracts, diagnostics.merged(&rejection)));
    }

    let clauses = with_declaration_root(context, owner.into_any(), |root| Ok(direct_contract_clauses(root)))?;

    let checked = context.resolve_symbol_query(SymbolQueryRequest::<CallablePredicateContractsQuery>::new(owner))?;

    let mut predicates = checked.value().to_vec();
    let mut uses_clauses = Vec::new();
    let mut diagnostics = checked.diagnostics().clone();

    let execution = bind_declared_execution_requirements(context, owner)?;

    diagnostics = diagnostics.merged(execution.diagnostics());

    let declared_execution_requirements = execution.into_parts().0;

    let mut has_static_constraints = false;

    for clause in clauses {
        match clause {
            ContractClauseSyntax::Requires(_) | ContractClauseSyntax::Ensures(_) => {}
            ContractClauseSyntax::With => has_static_constraints = true,
            ContractClauseSyntax::Uses(clause) => uses_clauses.push(clause),
        }
    }

    if has_static_constraints {
        bind_callable_static_constraints(context, owner.into_any(), &mut predicates, &mut diagnostics)?;
    }

    let capabilities = bind_trusted_capability_clauses(context, owner.into_any(), uses_clauses, None)?;

    diagnostics = diagnostics.merged(capabilities.diagnostics());

    let signature = context.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(owner))?;

    let (execution, trust, abi, properties) = match signature.value().callable_type() {
        bray_symbols::TypeExpressionTemplate::Callable(callable) => (
            callable.execution(),
            callable.trust(),
            callable.abi(),
            callable
                .phase_behaviors()
                .deferred_execution()
                .unwrap_or_else(|| callable.phase_behaviors().invocation())
                .execution_properties()
                .to_vec(),
        ),
        bray_symbols::TypeExpressionTemplate::Resolved(ty) => {
            let data = context.semantic_values.type_data(*ty);

            match data {
                TypeData::Callable(callable) => (
                    callable.execution(),
                    callable.trust(),
                    callable.abi(),
                    callable
                        .phase_behaviors()
                        .deferred_execution()
                        .unwrap_or_else(|| callable.phase_behaviors().invocation())
                        .execution_properties()
                        .to_vec(),
                ),
                _ => {
                    return Err(binding_contract(
                        SemanticQueryContext::Type(*ty),
                        SemanticQueryViolation::Unsupported(SemanticDataKind::CallableSignature),
                    ));
                }
            }
        }
        _ => {
            return Err(query_contract(
                owner.into_any(),
                CallableContractsQuery::KIND,
                SemanticQueryViolation::Unsupported(SemanticDataKind::CallableSignature),
            ));
        }
    };

    let definition = bray_symbols::CallableDefinitionId::try_new(owner.into_any()).ok_or_else(|| {
        query_contract(
            owner.into_any(),
            CallableContractsQuery::KIND,
            SemanticQueryViolation::Unsupported(SemanticDataKind::BoundUnit),
        )
    })?;

    let body_key = context
        .compilation()
        .callable_body_key(definition)
        .map_err(super::super::binding::binder_error)?;

    let body_behavior = match &body_key {
        Some(key) => {
            let behavior = context
                .compilation()
                .body_behavior_with_cancellation(key.clone(), context.cancellation())
                .map_err(super::super::binding::binder_error)?;

            diagnostics = diagnostics.merged(behavior.result().diagnostics());

            Some(behavior)
        }
        None => None,
    };

    let empty_dependency = context
        .semantic_values()
        .empty_dependency_contract_template()
        .unwrap_or_else(|error| panic!("semantic_value_binding_error in bind_callable_contracts: {error:?}"));

    let dependency = extend_dependency_contract_with_statics(
        context,
        empty_dependency,
        body_behavior
            .as_ref()
            .map_or(&[], |body| body.result().value().static_dependencies()),
    )?;

    let used_capabilities = body_behavior
        .as_ref()
        .map(|behavior| behavior.result().value().trusted_capability_uses());

    let capability_recovered = body_behavior
        .as_ref()
        .is_some_and(|behavior| behavior.result().value().is_recovered());

    let (mut invocation_behavior, mut deferred_execution_behavior) = callable_phase_behaviors(
        execution,
        abi,
        &properties,
        capabilities.value().iter().map(|capability| capability.requirement()),
        dependency,
        empty_dependency,
        declared_execution_requirements,
        body_behavior.as_ref().map(|behavior| behavior.result().value()),
    );

    if owner.into_any().kind() == bray_symbols::SymbolKind::Destructor
        && let Some(key) = &body_key
    {
        let body = context
            .compilation()
            .body_semantics_with_cancellation(key.clone(), context.cancellation())
            .map_err(super::super::binding::binder_error)?;

        invocation_behavior = invocation_behavior
            .with_receiver_cleanup(body.result().value().storage_flow().receiver_cleanup().iter().copied());
    }

    let may_unwind = if let Some(key) = body_key {
        let unwind = context
            .compilation()
            .unwind_behavior(key, context.cancellation())
            .map_err(super::super::binding::binder_error)?;

        unwind.result().value().may_unwind()
    } else {
        // A foreign ABI cannot propagate Bray panic or cancellation across its boundary.
        abi == bray_symbols::CallableAbi::Bray
    };

    match deferred_execution_behavior.take() {
        Some(deferred) => deferred_execution_behavior = Some(deferred.with_may_unwind(may_unwind)),
        None => invocation_behavior = invocation_behavior.with_may_unwind(may_unwind),
    }

    validate_trusted_capabilities(
        context,
        owner.into_any(),
        trust,
        capabilities.value(),
        used_capabilities,
        capability_recovered,
        &mut diagnostics,
    )?;

    Ok(DiagnosticResult::new(
        CallableContractSet::new(predicates, invocation_behavior, deferred_execution_behavior),
        diagnostics,
    ))
}

#[expect(
    clippy::too_many_arguments,
    reason = "callable phase normalization joins ABI, execution properties, declared requirements, dependencies, and body behavior"
)]
fn callable_phase_behaviors(
    execution: CallableExecution,
    abi: bray_symbols::CallableAbi,
    properties: &[bray_symbols::ExecutionProperty],
    trusted_capabilities: impl IntoIterator<Item = TrustedCapabilityRequirement>,
    dependencies: DependencyContractTemplateId,
    empty_dependencies: DependencyContractTemplateId,
    declared_execution_requirements: impl IntoIterator<Item = CallableExecutionRequirement>,
    body: Option<&bray_bound_tree::CheckedBodyBehavior>,
) -> (CallablePhaseBehavior, Option<CallablePhaseBehavior>) {
    let effects = body
        .into_iter()
        .flat_map(bray_bound_tree::CheckedBodyBehavior::effects)
        .copied();

    let capabilities = body
        .into_iter()
        .flat_map(bray_bound_tree::CheckedBodyBehavior::capabilities)
        .copied();

    let execution_requirements = declared_execution_requirements.into_iter().chain(
        body.into_iter()
            .flat_map(bray_bound_tree::CheckedBodyBehavior::execution_requirements)
            .copied(),
    );

    let lifecycle_obligations = body
        .into_iter()
        .flat_map(bray_bound_tree::CheckedBodyBehavior::lifecycle_obligations)
        .copied();

    let current_run_cancellation = body.map_or_else(
        || {
            if abi == bray_symbols::CallableAbi::Bray && !properties.contains(&bray_symbols::ExecutionProperty::Total) {
                CurrentRunCancellation::MayEnter
            } else {
                CurrentRunCancellation::NotEntered
            }
        },
        bray_bound_tree::CheckedBodyBehavior::current_run_cancellation,
    );

    let body_behavior = CallablePhaseBehavior::new(
        effects,
        capabilities,
        trusted_capabilities,
        execution_requirements,
        lifecycle_obligations,
        dependencies,
        current_run_cancellation,
    )
    .with_execution_properties(properties.iter().copied());

    match execution {
        CallableExecution::Synchronous => (body_behavior, None),
        CallableExecution::Asynchronous => (CallablePhaseBehavior::empty(empty_dependencies), Some(body_behavior)),
    }
}

fn bind_callable_static_constraints(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    predicates: &mut Vec<CallableContractClause>,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    let owner = GenericOwnerId::try_new(owner).expect("static callable constraints have a generic owner");

    let checked = context.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))?;

    *diagnostics = diagnostics.merged(checked.diagnostics());

    if checked.diagnostics().has_errors() {
        return Ok(());
    }

    let callable = CallableSymbolId::try_from_any(owner.symbol()).expect("static clauses belong to a callable");

    let template = context
        .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallableContractTemplateQuery>::new(callable))?;

    let bray_symbols::CallableContractTemplate::Source(source) = template.value() else {
        panic!("source static clauses retain their source template");
    };

    let expressions = source
        .expressions()
        .iter()
        .filter(|expression| expression.kind() == bray_symbols::DeclarationPredicateClauseKind::Static)
        .collect::<Vec<_>>();

    assert_eq!(
        expressions.len(),
        checked.value().constraints().len(),
        "static clauses retain each generic constraint identity"
    );

    for (constraint, expression) in checked.value().constraints().iter().zip(expressions) {
        let ordinal = expression.ordinal();

        let clause = match constraint.kind() {
            bray_symbols::CheckedConstraintKind::TraitSatisfaction { subject, application } => {
                CallableContractClause::trait_satisfaction(ordinal, subject, application)
            }
            bray_symbols::CheckedConstraintKind::Predicate(predicate) => {
                CallableContractClause::new(ordinal, CallableContractClauseKind::Static, predicate)
            }
            // Type equality and type conditions are enforced by the owning generic constraint, without a value predicate.
            bray_symbols::CheckedConstraintKind::TypeEquality { .. }
            | bray_symbols::CheckedConstraintKind::Condition { .. } => {
                continue;
            }
        };

        predicates.push(clause);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_base::NonEmptySharedStr;
    use bray_binder::SymbolQueryProvider;
    use bray_bound_tree::SemanticSelection;
    use bray_compiler_known::ImplementationHook;
    use bray_diagnostics::{DiagnosticArg, DiagnosticKind, DiagnosticRelatedLocationKind};
    use bray_symbols::{
        CallableContractTemplate, CallableContractsQuery, CallablePhaseBehavior, CallableSymbolId,
        DeclarationPredicateClauseKind, NativeLinkKind, NativeLinkRequirement, SymbolQueryRequest,
    };
    use bray_testing::assert_goal_state_diagnostic_kind;

    use crate::test_support::{
        TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE, compilation, compilation_with_options, diagnostic_kinds,
        only_call_selection, source_callable_body_key, source_function,
    };
    use crate::{Compilation, CompilationOptions, WorkerBudget};

    #[test]
    fn conjunctive_contracts_keep_trust_on_its_exact_operand() {
        let compilation = compilation(
            r#"
            trusted module app;
            trusted predicate live(value: u64);
            func checked(pos value: u64, ready: bool)
                requires(ready && trusted live(value))
            {}
        "#,
        );

        let contracts = callable_contracts(&compilation, "checked");

        assert!(!contracts.diagnostics().has_errors(), "{:?}", contracts.diagnostics());

        let predicates = contracts
            .value()
            .invocation_preconditions()
            .iter()
            .filter_map(|clause| clause.predicate())
            .collect::<Vec<_>>();

        assert_eq!(predicates.len(), 1);

        let condition = bray_checker::execution_condition_from_type_term(
            compilation
                .semantic_value_store()
                .expect("fixture compilation must provide its semantic value store"),
            predicates[0].condition().expect("fixture `condition` call must succeed"),
            2,
        )
        .expect("fixture `bray_checker::execution_condition_from_type_term` call must succeed");

        let bray_checker::ExecutionConditionKind::Operation(bray_bound_tree::BoundOperator::LogicalAnd, operands) =
            condition.kind()
        else {
            panic!("the contract retains its conjunction");
        };

        assert_eq!(operands.len(), 2);

        assert!(!matches!(operands[0].kind(), bray_checker::ExecutionConditionKind::Trusted(_)));

        assert!(
            matches!(operands[1].kind(), bray_checker::ExecutionConditionKind::Trusted(condition)
            if matches!(condition.as_ref().kind(), bray_checker::ExecutionConditionKind::Predicate(..)))
        );
    }

    #[test]
    fn trusted_callable_contracts_require_every_used_capability() {
        let compilation = trusted_capability_compilation("");

        let contracts = callable_contracts(&compilation, "outer");

        assert_eq!(
            diagnostic_kinds(contracts.diagnostics()),
            [DiagnosticKind::CheckingUndeclaredTrustedCapability]
        );

        let diagnostic = bray_testing::single_diagnostic(contracts.diagnostics());

        assert_eq!(
            diagnostic.args(),
            &[DiagnosticArg::referenced_name(
                bray_testing::diagnostic_name("foreign_call")
            )]
        );

        assert!(diagnostic.primary_span().is_some());

        assert_goal_state_diagnostic_kind(contracts.diagnostics(), DiagnosticKind::CheckingUndeclaredTrustedCapability);

        let rendered = bray_messages::DiagnosticRenderer::english().render(diagnostic);

        assert_eq!(
            rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>(),
            ["Add 'foreign_call' to the declaration's `uses(...)` clause."]
        );
    }

    #[test]
    fn callable_value_invocations_preserve_implementation_and_boundary_authority() {
        for (abi, declaration, expected) in [
            ("", "", None),
            ("", "uses(raw_memory)", Some(DiagnosticKind::CheckingUnusedTrustedCapability)),
            ("@abi(c)", "uses(foreign_call)", None),
            ("@abi(c)", "", Some(DiagnosticKind::CheckingUndeclaredTrustedCapability)),
        ] {
            let compilation = compilation(&format!(
                r#"
                trusted module app;

                trusted func outer(
                    pos entry: {abi} trusted func() -> u32 uses(raw_memory),
                )
                    {declaration}
                {{
                    _ = trusted entry();
                }}
                "#
            ));

            let contracts = callable_contracts(&compilation, "outer");

            assert_eq!(
                diagnostic_kinds(contracts.diagnostics()),
                expected.into_iter().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn trusted_callable_contracts_reject_unused_capabilities() {
        let compilation = compilation(
            r#"
            trusted module app;

            trusted func unused()
                uses(foreign_call) {}
        "#,
        );

        let contracts = callable_contracts(&compilation, "unused");

        assert_eq!(
            diagnostic_kinds(contracts.diagnostics()),
            [DiagnosticKind::CheckingUnusedTrustedCapability]
        );

        assert_goal_state_diagnostic_kind(contracts.diagnostics(), DiagnosticKind::CheckingUnusedTrustedCapability);

        let diagnostic = bray_testing::single_diagnostic(contracts.diagnostics());

        assert_eq!(
            diagnostic
                .primary_span()
                .unwrap_or_else(|| panic!("unused capability must retain its declaration"))
                .range()
                .len()
                .bytes(),
            12
        );
    }

    #[test]
    fn trusted_capabilities_require_trusted_callable_declarations() {
        let compilation = compilation(
            r#"
            module app;

            func ordinary()
                uses(foreign_call) {}
        "#,
        );

        let contracts = callable_contracts(&compilation, "ordinary");

        assert_eq!(
            diagnostic_kinds(contracts.diagnostics()),
            [DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable]
        );

        assert_goal_state_diagnostic_kind(
            contracts.diagnostics(),
            DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable,
        );

        let diagnostic = bray_testing::single_diagnostic(contracts.diagnostics());

        assert_eq!(
            diagnostic
                .primary_span()
                .unwrap_or_else(|| panic!("untrusted capability must retain its declaration"))
                .range()
                .len()
                .bytes(),
            12
        );
    }

    #[test]
    fn undeclared_capability_retains_every_causative_call_origin() {
        let compilation = trusted_capability_compilation_with_body(
            "",
            "    native_call();\n    native_call();\n    native_call();\n",
        );

        let contracts = callable_contracts(&compilation, "outer");

        assert_goal_state_diagnostic_kind(contracts.diagnostics(), DiagnosticKind::CheckingUndeclaredTrustedCapability);

        let diagnostic = bray_testing::single_diagnostic(contracts.diagnostics());

        assert_eq!(diagnostic.related_locations().len(), 2);

        assert!(
            diagnostic
                .related_locations()
                .iter()
                .all(|related| { related.kind() == DiagnosticRelatedLocationKind::RequirementOrigin })
        );
    }

    #[test]
    fn exact_trusted_capability_contracts_validate_without_diagnostics() {
        let compilation = trusted_capability_compilation("    uses(foreign_call)\n");

        let contracts = callable_contracts(&compilation, "outer");

        assert!(contracts.diagnostics().is_empty());
    }

    #[test]
    fn package_diagnostics_request_callable_contract_validation() {
        let compilation = trusted_capability_compilation("");

        assert!(
            compilation
                .semantic_diagnostics()
                .iter()
                .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::CheckingUndeclaredTrustedCapability })
        );
    }

    #[test]
    fn wrappers_do_not_inherit_callee_implementation_capabilities() {
        let compilation = compilation(TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE);

        let contracts = callable_contracts(&compilation, "outer");

        assert!(contracts.diagnostics().is_empty());
    }

    #[test]
    fn callable_contracts_retain_checked_predicate_dependencies() {
        let compilation = compilation(
            r#"
            module app;

            func checked(pos value: bool)
                requires(value) {}
        "#,
        );

        let contracts = callable_contracts(&compilation, "checked");

        let [precondition] = contracts.value().invocation_preconditions() else {
            panic!("requires clause must publish one precondition");
        };

        let Some(predicate) = precondition.predicate() else {
            panic!("requires clause must retain predicate meaning");
        };

        let dependency = compilation
            .semantic_value_store()
            .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"))
            .dependency_contract_template_data(predicate.dependency_contract());

        assert!(!dependency.requirements().is_empty());
    }

    #[test]
    fn async_static_access_belongs_to_deferred_execution() {
        let compilation = compilation(
            r#"
            module app;
            static Root: i32 = 1;
            async func read_root()
            {
                let value = Root;
                value;
            }
            "#,
        );

        let contracts = callable_contracts(&compilation, "read_root");

        let values = compilation
            .semantic_value_store()
            .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"));

        let invocation =
            values.dependency_contract_template_data(contracts.value().invocation_behavior().dependency_contract());

        let deferred = contracts
            .value()
            .deferred_execution_behavior()
            .unwrap_or_else(|| panic!("async callable must publish deferred behavior"));

        let deferred = values.dependency_contract_template_data(deferred.dependency_contract());

        assert!(contracts.diagnostics().is_empty(), "{:#?}", contracts.diagnostics());

        assert!(invocation.requirements().is_empty());
        assert_eq!(deferred.requirements().len(), 1);
    }

    #[test]
    fn execution_predicates_apply_to_the_phase_that_executes_the_body() {
        let compilation = compilation(
            r#"
            module app;

            func synchronous()
                requires(same_thread_execution()) {}

            async func asynchronous()
                requires(same_thread_execution()) {}
        "#,
        );

        let synchronous = callable_contracts(&compilation, "synchronous");
        let asynchronous = callable_contracts(&compilation, "asynchronous");

        assert_execution_requirement(
            &compilation,
            synchronous.value().invocation_behavior(),
            ImplementationHook::SameThreadExecution,
        );

        assert!(synchronous.value().deferred_execution_behavior().is_none());

        assert!(asynchronous.value().invocation_behavior().execution_requirements().is_empty());

        let deferred = asynchronous
            .value()
            .deferred_execution_behavior()
            .unwrap_or_else(|| panic!("async callable must publish deferred behavior"));

        assert_execution_requirement(&compilation, deferred, ImplementationHook::SameThreadExecution);
    }

    fn assert_execution_requirement(
        compilation: &Compilation,
        behavior: &CallablePhaseBehavior,
        expected: ImplementationHook,
    ) {
        let [requirement] = behavior.execution_requirements() else {
            panic!("phase must publish one execution requirement");
        };

        assert_eq!(
            compilation
                .available_compiler_known_symbols()
                .symbol_implementation(requirement.declaration()),
            Some(expected)
        );
    }

    #[test]
    fn selected_calls_retain_preconditions_and_normal_completion_postconditions() {
        let compilation = compilation(
            r#"
            module app;

            func caller()
            {
                checked(true);
            }

            func checked(pos value: bool) -> bool
                requires(value)
                ensures(result)
            {
                return value;
            }
        "#,
        );

        let selections = compilation
            .semantic_selections(source_callable_body_key(&compilation))
            .unwrap_or_else(|error| panic!("call selection must publish: {error:?}"));

        let selection = only_call_selection(selections.value());

        let SemanticSelection::Call(call) = selection.selection() else {
            panic!("caller selection must be a call");
        };

        let Some(CallableContractTemplate::Source(contract)) = call.contract() else {
            panic!("source call must retain its contract template");
        };

        let [precondition, postcondition] = contract.expressions() else {
            panic!("selected call must retain both contract predicates");
        };

        assert_eq!(precondition.kind(), DeclarationPredicateClauseKind::Requires);

        assert_eq!(postcondition.kind(), DeclarationPredicateClauseKind::Ensures);
    }

    #[test]
    fn callable_contract_predicates_must_be_boolean() {
        let compilation = compilation(
            r#"
            module app;

            func checked()
                requires(1) {}
        "#,
        );

        let contracts = callable_contracts(&compilation, "checked");

        assert_eq!(
            diagnostic_kinds(contracts.diagnostics()),
            [DiagnosticKind::CheckingIncompatibleExpressionType],
            "{:#?}",
            contracts.diagnostics()
        );
    }

    fn trusted_capability_compilation(outer_contract: &str) -> Compilation {
        trusted_capability_compilation_with_body(outer_contract, "    native_call();\n")
    }

    fn trusted_capability_compilation_with_body(outer_contract: &str, body: &str) -> Compilation {
        let source = format!(
            r#"
                trusted module app;
                @link(name = "native")
                @symbol(name = "native_call")
                @abi(c)
                extern trusted func native_call()
                    uses(foreign_call);
                trusted func outer()
                {outer_contract}{{
                {body}}}
            "#,
            outer_contract = outer_contract,
            body = body,
        );

        let Some(link) = NonEmptySharedStr::try_new("native") else {
            panic!("test link name must be valid");
        };

        let options = CompilationOptions::new(
            WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            crate::SelectedTarget::baseline(),
        )
        .with_native_link_inputs([NativeLinkRequirement::new(link, NativeLinkKind::Dynamic)]);

        compilation_with_options(&source, options)
    }

    fn callable_contracts(
        compilation: &Compilation,
        name: &str,
    ) -> Arc<bray_diagnostics::DiagnosticResult<<CallableContractsQuery as bray_symbols::SymbolQueryContract>::Value>>
    {
        let function = source_function(compilation, name);

        let binding_context = compilation
            .binding_context(&compilation.state.cancellation)
            .unwrap_or_else(|error| panic!("binder queries must be available: {error:?}"));

        binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(CallableSymbolId::from(
                function,
            )))
            .unwrap_or_else(|error| panic!("callable contracts must publish: {error:?}"))
    }

    #[test]
    fn callable_type_capabilities_use_their_formal_and_lexical_name_scopes() {
        for (source, valid) in [
            (
                r#"
                module app;
                callable Action = trusted func(pos value: u32) uses(raw_memory);
            "#,
                true,
            ),
            (
                r#"
                module app;
                callable Action = trusted func(pos raw_memory: u32) uses(raw_memory);
            "#,
                false,
            ),
            (
                r#"
                module app;
                func outer(pos action: trusted func(pos raw_memory: u32) uses(raw_memory)) {}
            "#,
                false,
            ),
            (
                r#"
                module app;
                func outer(pos raw_memory: u32, pos action: trusted func() uses(raw_memory)) {}
            "#,
                false,
            ),
        ] {
            let application = compilation(source);
            let diagnostics = application.check_diagnostics();

            if valid {
                assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
            } else {
                assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::BindingWrongNameKind);
            }
        }
    }
}
