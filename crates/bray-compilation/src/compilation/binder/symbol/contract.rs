// rust-style: allow(module-too-large, reason = "callable contract binding and validation form one publication transaction over shared syntax and symbol state")

use std::collections::{BTreeMap, BTreeSet};

use bray_binder::{
    BindingError, BindingQueryContext, BindingQueryError, PredicateClauseBindingContext,
    SymbolQueryProvider, bind_trusted_capability_clause,
};
use bray_diagnostics::{
    DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, DiagnosticResult,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableContractClause, CallableContractClauseKind, CallableContractSet,
    CallableContractsQuery, CallableExecution, CallableExecutionRequirement, CallablePhaseBehavior,
    CallablePredicateContractsQuery, CallableSignatureQuery, CallableSymbolId, CallableTrust,
    CheckedConstraint, CurrentRunCancellation, DependencyContractTemplateId, GenericConstraintSet,
    GenericConstraintsQuery, GenericDeclarationTemplateQuery, GenericOwnerId,
    GenericTypeConstraintsQuery, SymbolOrigin, SymbolQueryContract, SymbolQueryRequest,
    TrustedCapabilityRequirement, TrustedCapabilitySymbolId, TypeData,
};
use bray_syntax::{
    EnsuresClauseSyntax, ExpressionSyntax, RequiresClauseSyntax, SyntaxKind, SyntaxNodeView,
    SyntaxWalkControl, UsesClauseSyntax, WithClauseSyntax, syntax_node_view,
    walk_direct_child_nodes,
};

use super::binding::CompilationSymbolQueryEvaluator;
use super::cache::CompilationSymbolSemantics;
use super::declaration_body::{
    CheckedSourcePredicateSequence, checked_bound_predicates, checked_source_predicate_sequence,
    extend_dependency_contract_with_statics,
};
use super::surface::{symbol_ordinal, syntax_node_for_anchor, with_declaration_root};
use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext,
    semantic_contract_binding_error as binding_contract,
    symbol_query_contract_binding_error as query_contract,
};
use crate::compilation::diagnostics::source_diagnostic;
use crate::compilation::{
    SemanticDataKind, SemanticQueryContext, SemanticQueryViolation, SemanticSymbolCategory,
};
use crate::fact::SymbolQueryCache;

impl CompilationSymbolQueryEvaluator<GenericTypeConstraintsQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<GenericTypeConstraintsQuery> {
        &self.generic_type_constraints
    }
    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<GenericTypeConstraintsQuery>,
    ) -> BindingQueryResult<DiagnosticResult<GenericConstraintSet>> {
        bind_generic_type_constraints(context, request.owner())
    }
}

impl CompilationSymbolQueryEvaluator<GenericConstraintsQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<GenericConstraintsQuery> {
        &self.generic_constraints
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<GenericConstraintsQuery>,
    ) -> BindingQueryResult<DiagnosticResult<<GenericConstraintsQuery as SymbolQueryContract>::Value>>
    {
        bind_generic_constraints(context, request.symbol())
    }
}

impl CompilationSymbolQueryEvaluator<CallableContractsQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<CallableContractsQuery> {
        &self.callable_contracts
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<CallableContractsQuery>,
    ) -> BindingQueryResult<DiagnosticResult<<CallableContractsQuery as SymbolQueryContract>::Value>>
    {
        bind_callable_contracts(context, request.owner())
    }
}

impl CompilationSymbolQueryEvaluator<CallablePredicateContractsQuery>
    for CompilationSymbolSemantics
{
    fn cache(&self) -> &SymbolQueryCache<CallablePredicateContractsQuery> {
        &self.callable_predicate_contracts
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<CallablePredicateContractsQuery>,
    ) -> BindingQueryResult<DiagnosticResult<std::sync::Arc<[CallableContractClause]>>> {
        bind_callable_predicate_contracts(context, request.owner())
    }
}

fn bind_callable_predicate_contracts(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<DiagnosticResult<std::sync::Arc<[CallableContractClause]>>> {
    if let Some(address) = context.imported_semantic_address(owner.into_any())? {
        let imported = super::imported::imported_callable_contracts(context, address)?;

        return Ok(DiagnosticResult::new(
            imported
                .value()
                .invocation_preconditions()
                .iter()
                .chain(imported.value().normal_completion_postconditions())
                .copied()
                .collect(),
            imported.into_parts().1,
        ));
    }

    let clauses = with_declaration_root(context, owner.into_any(), |root| {
        Ok(direct_contract_clauses(root))
    })?;

    let mut predicates = Vec::new();
    let mut execution = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    for clause in clauses {
        match clause {
            ContractClauseSyntax::Requires(clause) => bind_callable_predicates(
                context,
                owner.into_any(),
                syntax_node_view(&clause),
                clause.expressions(),
                CallableContractClauseKind::Requires,
                &mut predicates,
                &mut execution,
                &mut diagnostics,
            )?,
            ContractClauseSyntax::Ensures(clause) => bind_callable_predicates(
                context,
                owner.into_any(),
                syntax_node_view(&clause),
                clause.expressions(),
                CallableContractClauseKind::Ensures,
                &mut predicates,
                &mut execution,
                &mut diagnostics,
            )?,
            ContractClauseSyntax::Uses(_) | ContractClauseSyntax::With => {}
        }
    }

    let groups = with_declaration_root(context, owner.into_any(), |root| {
        Ok(conditional_postconditions(root))
    })?;

    for (guards, clause) in groups {
        let mut entry = Vec::new();

        for guard in guards {
            bind_callable_predicates(
                context,
                owner.into_any(),
                syntax_node_view(&guard),
                [guard.condition()],
                CallableContractClauseKind::Requires,
                &mut entry,
                &mut execution,
                &mut diagnostics,
            )?;
        }

        let mut posts = Vec::new();

        bind_callable_predicates(
            context,
            owner.into_any(),
            syntax_node_view(&clause),
            clause.expressions(),
            CallableContractClauseKind::Ensures,
            &mut posts,
            &mut execution,
            &mut diagnostics,
        )?;

        for post in posts {
            let predicate = post.predicate().expect("checked ensures is a predicate");
            let mut condition = predicate.condition();

            let mut dependencies = context
                .semantic_values()
                .dependency_contract_template_data(predicate.dependency_contract())
                .requirements()
                .to_vec();

            for guard in &entry {
                let guard = guard.predicate().expect("checked guard is a predicate");

                dependencies.extend_from_slice(
                    context
                        .semantic_values()
                        .dependency_contract_template_data(guard.dependency_contract())
                        .requirements(),
                );

                condition = guarded_postcondition(context, guard.condition(), condition)?;
            }

            let dependency = context
                .semantic_values()
                .intern_dependency_contract_template(
                    bray_symbols::DependencyContractTemplateData::new(dependencies),
                )
                .map_err(BindingQueryError::SemanticValue)?;

            let predicate = bray_symbols::PredicateSemanticSummary::new(dependency)
                .with_condition(condition, predicate.domain())
                .with_assertion(predicate.assertion());

            predicates.push(CallableContractClause::new(
                post.ordinal(),
                CallableContractClauseKind::Ensures,
                predicate,
            ));
        }
    }

    predicates.sort_by_key(|clause| clause.ordinal());

    Ok(DiagnosticResult::new(predicates.into(), diagnostics))
}

pub(in crate::compilation::binder::symbol) fn guarded_postcondition(
    context: &CompilationBindingContext<'_>,
    guard: Option<bray_symbols::ConstantTermId>,
    post: Option<bray_symbols::ConstantTermId>,
) -> BindingQueryResult<Option<bray_symbols::ConstantTermId>> {
    let (Some(guard), Some(post)) = (guard, post) else {
        return Ok(None);
    };

    let values = context.semantic_values();

    let guard = values
        .intern_constant_term(bray_symbols::ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::EntryCondition,
            operand: guard,
        })
        .map_err(BindingQueryError::SemanticValue)?;

    let negated = values
        .intern_constant_term(bray_symbols::ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::LogicalNot,
            operand: guard,
        })
        .map_err(BindingQueryError::SemanticValue)?;

    values
        .intern_constant_term(bray_symbols::ConstantTermData::Binary {
            operation: bray_symbols::ConstantBinaryOperation::LogicalOr,
            left: negated,
            right: post,
        })
        .map(Some)
        .map_err(BindingQueryError::SemanticValue)
}

pub(in crate::compilation::binder::symbol) fn conditional_postconditions(
    root: SyntaxNodeView<'_>,
) -> Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)> {
    fn collect(
        clause: bray_syntax::WhenClauseSyntax,
        guards: &mut Vec<bray_syntax::WhenClauseSyntax>,
        output: &mut Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)>,
    ) {
        guards.push(clause.clone());

        output.extend(clause.ensures_clauses().map(|post| (guards.clone(), post)));

        for nested in clause.when_clauses() {
            collect(nested, guards, output);
        }

        guards.pop();
    }

    let mut output = Vec::new();

    walk_direct_child_nodes(&root, |node| {
        if let Some(clause) = node.cast::<bray_syntax::WhenClauseSyntax>() {
            collect(clause, &mut Vec::new(), &mut output);
        }

        SyntaxWalkControl::SkipChildren
    });

    output
}

fn bind_generic_type_constraints(
    context: &CompilationBindingContext<'_>,
    generic_owner: GenericOwnerId,
) -> BindingQueryResult<DiagnosticResult<GenericConstraintSet>> {
    let template = context.resolve_symbol_query(SymbolQueryRequest::<
        GenericDeclarationTemplateQuery,
    >::new(generic_owner))?;

    let mut constraints = Vec::new();
    let mut diagnostics = template.diagnostics().clone();

    for source in template.value().constraints() {
        let constraint = match source {
            bray_symbols::GenericConstraintTemplate::TraitSatisfaction { .. } => {
                resolve_trait_satisfaction_constraint(context, source, &mut diagnostics)?
            }
            bray_symbols::GenericConstraintTemplate::TypeEquality { .. } => {
                resolve_type_equality_constraint(context, source, &mut diagnostics)?
            }
            bray_symbols::GenericConstraintTemplate::Source { .. } => continue,
            bray_symbols::GenericConstraintTemplate::Resolved(constraint) => {
                if matches!(
                    constraint.kind(),
                    bray_symbols::CheckedConstraintKind::Predicate(_)
                ) {
                    continue;
                }

                *constraint
            }
        };

        constraints.push(constraint);
    }

    Ok(DiagnosticResult::new(
        GenericConstraintSet::new(constraints),
        diagnostics,
    ))
}

fn bind_generic_constraints(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
) -> BindingQueryResult<DiagnosticResult<<GenericConstraintsQuery as SymbolQueryContract>::Value>> {
    let generic_owner = GenericOwnerId::try_new(owner).ok_or_else(|| {
        query_contract(
            owner,
            GenericConstraintsQuery::KIND,
            SemanticQueryViolation::UnexpectedSymbolKind {
                expected: SemanticSymbolCategory::GenericOwner,
                actual: owner.kind(),
            },
        )
    })?;

    let template = context.resolve_symbol_query(SymbolQueryRequest::<
        GenericDeclarationTemplateQuery,
    >::new(generic_owner))?;

    // The published constraint query owns the Arc-backed template diagnostics independently.
    let template_diagnostics = template.diagnostics().clone();

    if context.imported_semantic_address(owner)?.is_some() {
        let constraints = template
            .value()
            .constraints()
            .iter()
            .map(|constraint| {
                constraint.resolved().ok_or_else(|| {
                    query_contract(
                        owner,
                        GenericConstraintsQuery::KIND,
                        SemanticQueryViolation::Missing(SemanticDataKind::GenericConstraint),
                    )
                })
            })
            .collect::<BindingQueryResult<Vec<_>>>()?;

        return Ok(DiagnosticResult::new(
            GenericConstraintSet::new(constraints),
            template_diagnostics,
        ));
    }

    let catalog_sources = if context.symbols.declaration_syntax_anchor(owner).is_none()
        && template.value().constraints().iter().any(|constraint| {
            matches!(
                constraint,
                bray_symbols::GenericConstraintTemplate::Source { .. }
            )
        }) {
        with_declaration_root(context, owner, |root| {
            let mut sources = BTreeMap::new();

            walk_direct_child_nodes(&root, |node| {
                if let Some(clause) = node.cast::<WithClauseSyntax>() {
                    for expression in clause.expressions() {
                        sources.insert(
                            bray_declarations::SyntaxAnchor::from_node(&expression),
                            (clause.clone(), expression),
                        );
                    }
                }

                SyntaxWalkControl::SkipChildren
            });

            Ok(sources)
        })?
    } else {
        BTreeMap::new()
    };

    let headers = context.resolve_symbol_query(
        SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(generic_owner),
    )?;

    let mut constraints = headers.value().constraints().to_vec();
    let mut diagnostics = template_diagnostics.merged(headers.diagnostics());

    for source in template.value().constraints() {
        let constraint = match source {
            bray_symbols::GenericConstraintTemplate::Source {
                ordinal,
                unit,
                expression,
            } => {
                let (unit, expression) = if context
                    .symbols
                    .declaration_syntax_anchor(owner)
                    .is_some()
                {
                    (
                        syntax_node_for_anchor(context, *unit)?,
                        syntax_node_for_anchor(context, expression.syntax())?
                            .cast::<ExpressionSyntax>()
                            .expect("generic constraint template must retain an expression anchor"),
                    )
                } else {
                    let (clause, expression) = catalog_sources.get(&expression.syntax()).expect(
                        "catalog generic constraint must retain its declaration expression",
                    );

                    (syntax_node_view(clause), expression.clone())
                };

                let result = if context.symbols.declaration_syntax_anchor(owner).is_some() {
                    let key = context
                        .compilation()
                        .constraint_unit_key(
                            owner,
                            bray_declarations::SyntaxAnchor::from_node(&unit),
                        )
                        .map_err(super::binding::binder_error)?;

                    let checked = checked_source_predicate_sequence(context, key)?;

                    DiagnosticResult::new(checked.predicates, checked.diagnostics)
                } else {
                    checked_bound_predicates(
                        context,
                        owner,
                        unit,
                        vec![expression],
                        PredicateClauseBindingContext::GenericConstraint,
                    )?
                };

                let (predicates, clause_diagnostics) = result.into_parts();

                diagnostics = diagnostics.merged(&clause_diagnostics);

                let [predicate] = predicates.as_slice() else {
                    return Err(query_contract(
                        owner,
                        GenericConstraintsQuery::KIND,
                        SemanticQueryViolation::CountMismatch {
                            data: SemanticDataKind::GenericConstraint,
                            expected: 1,
                            actual: predicates.len(),
                        },
                    ));
                };

                CheckedConstraint::new(*ordinal, *predicate)
            }
            _ => continue,
        };

        constraints.push(constraint);
    }

    constraints.sort_unstable_by_key(|constraint| constraint.ordinal());

    Ok(DiagnosticResult::new(
        GenericConstraintSet::new(constraints),
        diagnostics,
    ))
}

fn bind_callable_contracts(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<DiagnosticResult<<CallableContractsQuery as SymbolQueryContract>::Value>> {
    if let Some(address) = context.imported_semantic_address(owner.into_any())? {
        let contracts = super::imported::imported_callable_contracts(context, address)?;
        let rejection = super::imported::target_mismatch(context, owner.into_any(), address)?;

        let (contracts, diagnostics) = contracts.into_parts();

        // The contract set query is cached per callable and every checked call reads it,
        // so the callable's target facts are checked once here.
        return Ok(DiagnosticResult::new(contracts, diagnostics.merged(&rejection)));
    }

    let clauses = with_declaration_root(context, owner.into_any(), |root| {
        Ok(direct_contract_clauses(root))
    })?;

    let checked = context.resolve_symbol_query(SymbolQueryRequest::<
        CallablePredicateContractsQuery,
    >::new(owner))?;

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
        bind_callable_static_constraints(
            context,
            owner.into_any(),
            &mut predicates,
            &mut diagnostics,
        )?;
    }

    let capabilities =
        bind_trusted_capability_clauses(context, owner.into_any(), uses_clauses, None)?;

    diagnostics = diagnostics.merged(capabilities.diagnostics());

    let signature =
        context.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(owner))?;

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

            match &*data {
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

    let definition =
        bray_symbols::CallableDefinitionId::try_new(owner.into_any()).ok_or_else(|| {
            query_contract(
                owner.into_any(),
                CallableContractsQuery::KIND,
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundUnit),
            )
        })?;

    let body_key = context
        .compilation()
        .callable_body_key(definition)
        .map_err(super::binding::binder_error)?;

    let body_behavior = match &body_key {
        Some(key) => {
            let behavior = context
                .compilation()
                .body_behavior_with_cancellation(key.clone(), context.cancellation())
                .map_err(super::binding::binder_error)?;

            diagnostics = diagnostics.merged(behavior.result().diagnostics());

            Some(behavior)
        }
        None => None,
    };

    let empty_dependency = context
        .semantic_values()
        .empty_dependency_contract_template()
        .unwrap_or_else(|error| {
            panic!("semantic_value_binding_error in bind_callable_contracts: {error:?}")
        });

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
        capabilities
            .value()
            .iter()
            .map(|capability| capability.requirement()),
        dependency,
        empty_dependency,
        declared_execution_requirements,
        body_behavior
            .as_ref()
            .map(|behavior| behavior.result().value()),
    );

    if owner.into_any().kind() == bray_symbols::SymbolKind::Destructor
        && let Some(key) = &body_key
    {
        let body = context
            .compilation()
            .body_semantics_with_cancellation(key.clone(), context.cancellation())
            .map_err(super::binding::binder_error)?;

        invocation_behavior = invocation_behavior.with_receiver_cleanup(
            body.result()
                .value()
                .storage_flow()
                .receiver_cleanup()
                .iter()
                .copied(),
        );
    }

    let may_unwind = if let Some(key) = body_key {
        let unwind = context
            .compilation()
            .unwind_behavior(key, context.cancellation())
            .map_err(super::binding::binder_error)?;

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

pub(in crate::compilation) fn bind_declared_execution_requirements(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<DiagnosticResult<Vec<CallableExecutionRequirement>>> {
    if context.symbols.symbol_origin(owner.into_any()) != Some(SymbolOrigin::Source) {
        return Ok(DiagnosticResult::without_diagnostics(Vec::new()));
    }

    let clauses = with_declaration_root(context, owner.into_any(), |root| {
        Ok(direct_contract_clauses(root))
    })?;

    let mut requirements = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    for clause in clauses {
        let ContractClauseSyntax::Requires(clause) = clause else {
            continue;
        };

        let checked =
            checked_callable_predicates(context, owner.into_any(), syntax_node_view(&clause))?;

        diagnostics = diagnostics.merged(&checked.diagnostics);
        requirements.extend(checked.execution_requirements);
    }

    Ok(DiagnosticResult::new(requirements, diagnostics))
}

pub(in crate::compilation) fn bind_declared_trusted_capabilities(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<DiagnosticResult<Vec<DeclaredTrustedCapability>>> {
    let clauses = with_declaration_root(context, owner.into_any(), |root| {
        Ok(direct_contract_clauses(root))
    })?;

    bind_trusted_capability_clauses(
        context,
        owner.into_any(),
        clauses.into_iter().filter_map(|clause| match clause {
            ContractClauseSyntax::Uses(clause) => Some(clause),
            ContractClauseSyntax::Requires(_)
            | ContractClauseSyntax::Ensures(_)
            | ContractClauseSyntax::With => None,
        }),
        None,
    )
}

pub(in crate::compilation) fn bind_trusted_capability_clauses(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    clauses: impl IntoIterator<Item = UsesClauseSyntax>,
    parameters: Option<&bray_syntax::ParameterListSyntax>,
) -> BindingQueryResult<DiagnosticResult<Vec<DeclaredTrustedCapability>>> {
    let mut capabilities = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    for clause in clauses {
        let result = bind_trusted_capability_clause(context, owner, &clause, parameters)?;

        let (symbols, clause_diagnostics) = result.into_parts();

        diagnostics = diagnostics.merged(&clause_diagnostics);

        for capability in symbols {
            let ordinal = symbol_ordinal(capabilities.len())?;

            capabilities.push(DeclaredTrustedCapability::new(
                TrustedCapabilityRequirement::new(ordinal, capability.symbol()),
                capability.source(),
            ));
        }
    }

    Ok(DiagnosticResult::new(capabilities, diagnostics))
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::compilation) struct DeclaredTrustedCapability {
    requirement: TrustedCapabilityRequirement,
    source: bray_declarations::SyntaxAnchor,
}

impl DeclaredTrustedCapability {
    const fn new(
        requirement: TrustedCapabilityRequirement,
        source: bray_declarations::SyntaxAnchor,
    ) -> Self {
        Self {
            requirement,
            source,
        }
    }

    pub(in crate::compilation) const fn requirement(self) -> TrustedCapabilityRequirement {
        self.requirement
    }

    const fn capability(self) -> TrustedCapabilitySymbolId {
        *self.requirement.capability()
    }

    const fn source(self) -> bray_declarations::SyntaxAnchor {
        self.source
    }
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
            if abi == bray_symbols::CallableAbi::Bray
                && !properties.contains(&bray_symbols::ExecutionProperty::Total)
            {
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
        CallableExecution::Asynchronous => (
            CallablePhaseBehavior::empty(empty_dependencies),
            Some(body_behavior),
        ),
    }
}

pub(in crate::compilation) fn validate_trusted_capabilities(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    trust: CallableTrust,
    declared: &[DeclaredTrustedCapability],
    used: Option<&[bray_bound_tree::TrustedCapabilityUse]>,
    is_recovered: bool,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    let has_body = used.is_some();
    let mut declared_by_capability = BTreeMap::<_, BTreeSet<_>>::new();

    for capability in declared {
        declared_by_capability
            .entry(capability.capability())
            .or_default()
            .insert(capability.source());
    }

    let used_by_capability = used
        .unwrap_or_default()
        .iter()
        .map(|use_| (use_.capability(), use_))
        .collect::<BTreeMap<_, _>>();

    let declared = declared_by_capability
        .keys()
        .copied()
        .collect::<BTreeSet<_>>();

    let used = used_by_capability.keys().copied().collect::<BTreeSet<_>>();

    if declared.is_empty() && used.is_empty() {
        return Ok(());
    }

    if trust != CallableTrust::Trusted {
        let anchor = context
            .symbols
            .declaration_syntax_anchor(owner)
            .ok_or_else(|| {
                query_contract(
                    owner,
                    CallableContractsQuery::KIND,
                    SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
                )
            })?;

        for capability in declared.union(&used) {
            diagnostics.add(trusted_capability_diagnostic(
                context,
                trusted_capability_origins(
                    *capability,
                    &declared_by_capability,
                    &used_by_capability,
                ),
                anchor,
                DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable,
                *capability,
            )?);
        }

        return Ok(());
    }

    if !has_body {
        return Ok(());
    }

    let anchor = context
        .symbols
        .declaration_syntax_anchor(owner)
        .ok_or_else(|| {
            query_contract(
                owner,
                CallableContractsQuery::KIND,
                SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
            )
        })?;

    for capability in used.difference(&declared) {
        diagnostics.add(trusted_capability_diagnostic(
            context,
            used_by_capability
                .get(capability)
                .into_iter()
                .flat_map(|use_| use_.sources().iter().map(|source| source.syntax())),
            anchor,
            DiagnosticKind::CheckingUndeclaredTrustedCapability,
            *capability,
        )?);
    }

    if is_recovered {
        return Ok(());
    }

    for capability in declared.difference(&used) {
        diagnostics.add(trusted_capability_diagnostic(
            context,
            declared_by_capability
                .get(capability)
                .into_iter()
                .flat_map(|origins| origins.iter().copied()),
            anchor,
            DiagnosticKind::CheckingUnusedTrustedCapability,
            *capability,
        )?);
    }

    Ok(())
}

fn trusted_capability_diagnostic(
    context: &CompilationBindingContext<'_>,
    origins: impl IntoIterator<Item = bray_declarations::SyntaxAnchor>,
    fallback: bray_declarations::SyntaxAnchor,
    kind: DiagnosticKind,
    capability: TrustedCapabilitySymbolId,
) -> BindingQueryResult<bray_diagnostics::Diagnostic> {
    let name = context
        .symbols
        .member_name(capability.into())
        .ok_or_else(|| {
            binding_contract(
                SemanticQueryContext::Symbol(capability.into()),
                SemanticQueryViolation::Missing(SemanticDataKind::MemberName),
            )
        })?;

    let origins = origins.into_iter().collect::<BTreeSet<_>>();
    let anchor = origins.first().copied().unwrap_or(fallback);
    let span = SourceSpan::new(anchor.source_id(), anchor.range());

    let mut diagnostic = source_diagnostic(anchor, kind)
        .with_arg(DiagnosticArg::referenced_name(bray_diagnostics::DiagnosticName::of(&name)))
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::InvalidTrustedCapabilityRequirement,
            span,
        ));

    for origin in origins.into_iter().skip(1) {
        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::RequirementOrigin,
            SourceSpan::new(origin.source_id(), origin.range()),
        ));
    }

    Ok(diagnostic)
}

fn trusted_capability_origins<'a>(
    capability: TrustedCapabilitySymbolId,
    declared: &'a BTreeMap<TrustedCapabilitySymbolId, BTreeSet<bray_declarations::SyntaxAnchor>>,
    used: &'a BTreeMap<TrustedCapabilitySymbolId, &bray_bound_tree::TrustedCapabilityUse>,
) -> impl Iterator<Item = bray_declarations::SyntaxAnchor> + 'a {
    declared
        .get(&capability)
        .into_iter()
        .flat_map(|origins| origins.iter().copied())
        .chain(
            used.get(&capability)
                .into_iter()
                .flat_map(|use_| use_.sources().iter().map(|source| source.syntax())),
        )
}

pub(in crate::compilation) enum ContractClauseSyntax {
    Requires(RequiresClauseSyntax),
    Ensures(EnsuresClauseSyntax),
    With,
    Uses(UsesClauseSyntax),
}

#[expect(
    clippy::too_many_arguments,
    reason = "predicate binding retains source ownership, clause kind, semantic requirements, and diagnostics"
)]
fn bind_callable_predicates(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'_>,
    expressions: impl IntoIterator<Item = ExpressionSyntax>,
    kind: CallableContractClauseKind,
    predicates: &mut Vec<CallableContractClause>,
    execution_requirements: &mut Vec<CallableExecutionRequirement>,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    let expressions = expressions.into_iter().collect::<Vec<_>>();

    let callable =
        CallableSymbolId::try_from_any(owner).expect("caller predicates belong to a callable");

    let template = context.resolve_symbol_query(SymbolQueryRequest::<
        bray_symbols::CallableContractTemplateQuery,
    >::new(callable))?;

    let bray_symbols::CallableContractTemplate::Source(source) = template.value() else {
        panic!("source caller predicates retain their source template");
    };

    let anchor = bray_declarations::SyntaxAnchor::from_node(&syntax);

    let ordinals = source
        .expressions()
        .iter()
        .filter(|expression| expression.unit_syntax() == anchor)
        .map(|expression| expression.ordinal())
        .collect::<Vec<_>>();

    let checked = if context.symbols.symbol_origin(owner) == Some(SymbolOrigin::Source) {
        checked_callable_predicates(context, owner, syntax)?
    } else {
        let (predicates, diagnostics) = checked_bound_predicates(
            context,
            owner,
            syntax,
            expressions,
            PredicateClauseBindingContext::CallableContract(kind),
        )?
        .into_parts();

        CheckedSourcePredicateSequence {
            predicates,
            diagnostics,
            execution_requirements: Vec::new(),
        }
    };

    *diagnostics = diagnostics.merged(&checked.diagnostics);

    if kind == CallableContractClauseKind::Requires {
        execution_requirements.extend(checked.execution_requirements);
    }

    assert_eq!(
        ordinals.len(),
        checked.predicates.len(),
        "checked predicate clauses retain source identities"
    );

    for (predicate, ordinal) in checked.predicates.into_iter().zip(ordinals) {
        predicates.push(CallableContractClause::new(ordinal, kind, predicate));
    }

    Ok(())
}

fn checked_callable_predicates(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'_>,
) -> BindingQueryResult<CheckedSourcePredicateSequence> {
    checked_source_predicate_sequence(
        context,
        contract_clause_key(context, owner, bray_declarations::SyntaxAnchor::from_node(&syntax))?,
    )
}

/// Returns the target facts that the constants in a source callable's contract read.
pub(in crate::compilation) fn contract_target_inputs(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<bray_symbols::TargetInputs> {
    let clauses = with_declaration_root(context, owner.into_any(), |root| {
        Ok(direct_contract_clauses(root))
    })?;

    let groups = with_declaration_root(context, owner.into_any(), |root| {
        Ok(conditional_postconditions(root))
    })?;

    let mut targets = bray_symbols::TargetInputs::EMPTY;

    let mut include = |syntax: SyntaxNodeView<'_>| -> BindingQueryResult<()> {
        let key = contract_clause_key(
            context,
            owner.into_any(),
            bray_declarations::SyntaxAnchor::from_node(&syntax),
        )?;

        let compilation = context.compilation();

        let bound = compilation
            .bound_unit_with_cancellation(key.clone(), context.cancellation)
            .map_err(super::binding::binder_error)?;

        let semantics = compilation
            .expression_semantics_with_cancellation(key, context.cancellation)
            .map_err(super::binding::binder_error)?;

        let unit = compilation
            .constant_target_inputs(bound.result().value(), semantics.result().value(), context.cancellation)
            .map_err(super::binding::binder_error)?;

        targets = targets.union(&unit);

        Ok(())
    };

    for clause in clauses {
        match clause {
            ContractClauseSyntax::Requires(clause) => include(syntax_node_view(&clause))?,
            ContractClauseSyntax::Ensures(clause) => include(syntax_node_view(&clause))?,
            ContractClauseSyntax::Uses(_) | ContractClauseSyntax::With => {}
        }
    }

    for (guards, clause) in groups {
        for guard in guards {
            include(syntax_node_view(&guard))?;
        }

        include(syntax_node_view(&clause))?;
    }

    Ok(targets)
}

/// Returns the checked meaning of one source contract entry, before a group's guards combine with it.
pub(in crate::compilation) fn contract_entry_predicate(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
    entries: &[bray_symbols::CallableContractExpressionTemplate],
    ordinal: bray_symbols::SymbolOrdinal,
) -> BindingQueryResult<DiagnosticResult<Option<bray_symbols::PredicateSemanticSummary>>> {
    let entry = entries
        .iter()
        .find(|entry| entry.ordinal() == ordinal)
        .expect("selected contract entry retains its source expression");

    // Entries of one clause share its unit and keep their source order.
    let index = entries
        .iter()
        .filter(|other| other.unit_syntax() == entry.unit_syntax())
        .position(|other| other.ordinal() == ordinal)
        .expect("contract entry belongs to its own clause");

    let checked = checked_source_predicate_sequence(
        context,
        contract_clause_key(context, owner.into_any(), entry.unit_syntax())?,
    )?;

    Ok(DiagnosticResult::new(
        checked.predicates.get(index).copied(),
        checked.diagnostics,
    ))
}

fn contract_clause_key(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: bray_declarations::SyntaxAnchor,
) -> BindingQueryResult<bray_bound_tree::BoundUnitKey> {
    let owner_key = context.symbols.symbol_key(owner).cloned().ok_or_else(|| {
        query_contract(
            owner,
            CallableContractsQuery::KIND,
            SemanticQueryViolation::Missing(SemanticDataKind::SymbolKey),
        )
    })?;

    let source = context
        .compilation()
        .bound_source(syntax)
        .map_err(super::binding::binder_error)?;

    bray_bound_tree::BoundUnitKey::contract_clause(owner_key, source).ok_or(
        BindingQueryError::Binding(BindingError::InvalidUnitKey { source, owner }),
    )
}

fn resolve_trait_satisfaction_constraint(
    context: &CompilationBindingContext<'_>,
    constraint: &bray_symbols::GenericConstraintTemplate,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<CheckedConstraint> {
    let query_context = constraint_context(constraint);

    let Some((subject, application)) = constraint.trait_satisfaction_templates() else {
        return Err(binding_contract(
            query_context,
            SemanticQueryViolation::Unsupported(SemanticDataKind::GenericConstraint),
        ));
    };

    let (subject, application) = resolve_trait_satisfaction_templates(
        context,
        subject,
        application,
        query_context,
        diagnostics,
    )?;

    Ok(CheckedConstraint::trait_satisfaction(
        constraint.ordinal(),
        subject,
        application,
    ))
}

fn resolve_type_equality_constraint(
    context: &CompilationBindingContext<'_>,
    constraint: &bray_symbols::GenericConstraintTemplate,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<CheckedConstraint> {
    let query_context = constraint_context(constraint);

    let Some((left, right)) = constraint.type_equality_templates() else {
        return Err(binding_contract(
            query_context,
            SemanticQueryViolation::Unsupported(SemanticDataKind::GenericConstraint),
        ));
    };

    let left = resolve_type_template(context, left, query_context.clone(), diagnostics)?;
    let right = resolve_type_template(context, right, query_context, diagnostics)?;

    Ok(CheckedConstraint::type_equality(
        constraint.ordinal(),
        left,
        right,
    ))
}

fn resolve_type_template(
    context: &CompilationBindingContext<'_>,
    template: &bray_symbols::TypeExpressionTemplate,
    query_context: SemanticQueryContext,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<bray_symbols::TypeId> {
    let mut terms = BTreeMap::new();

    for occurrence in template.constant_expressions() {
        let result = context
            .compilation()
            .embedded_constant_term_with_cancellation(occurrence, context.cancellation())
            .map_err(super::binding::binder_error)?;

        *diagnostics = diagnostics.merged(result.diagnostics());
        terms.insert(occurrence.key(), *result.value());
    }

    let constants = bray_checker::CheckedConstantTerms::try_from_terms(terms)
        .map_err(checked_constant_terms_binding_error)?;

    bray_checker::resolve_type_expression_template(context.semantic_values, template, &constants)
        .ok_or_else(|| missing_semantic_data(query_context, SemanticDataKind::Type))
}

fn resolve_trait_satisfaction_templates(
    context: &CompilationBindingContext<'_>,
    subject: &bray_symbols::TypeExpressionTemplate,
    application: &bray_symbols::TraitApplicationTemplate,
    query_context: SemanticQueryContext,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<(bray_symbols::TypeId, bray_symbols::TraitApplicationId)> {
    let mut terms = BTreeMap::new();

    for occurrence in subject
        .constant_expressions()
        .into_iter()
        .chain(application.constant_expressions())
    {
        let result = context
            .compilation()
            .embedded_constant_term_with_cancellation(occurrence, context.cancellation())
            .map_err(super::binding::binder_error)?;

        *diagnostics = diagnostics.merged(result.diagnostics());
        terms.insert(occurrence.key(), *result.value());
    }

    let constants = bray_checker::CheckedConstantTerms::try_from_terms(terms)
        .map_err(checked_constant_terms_binding_error)?;

    let subject = bray_checker::resolve_type_expression_template(
        context.semantic_values,
        subject,
        &constants,
    )
    .ok_or_else(|| missing_semantic_data(query_context.clone(), SemanticDataKind::Type))?;

    let application = bray_checker::resolve_trait_application_template(
        context.semantic_values,
        application,
        &constants,
    )
    .ok_or_else(|| missing_semantic_data(query_context, SemanticDataKind::TraitApplication))?;

    Ok((subject, application))
}

fn checked_constant_terms_binding_error(
    cause: bray_checker::CheckedConstantTermsBuildError,
) -> BindingQueryError<crate::fact::FactQueryError> {
    panic!("checked constant terms must have unique occurrences: {cause:?}")
}

fn constraint_context(
    constraint: &bray_symbols::GenericConstraintTemplate,
) -> SemanticQueryContext {
    constraint
        .unit_syntax()
        .map(|unit| SemanticQueryContext::Source(unit.source_id()))
        .unwrap_or(SemanticQueryContext::Fact(
            crate::fact::CompilationFactKey::CheckDiagnostics,
        ))
}

fn missing_semantic_data(
    context: SemanticQueryContext,
    data: SemanticDataKind,
) -> BindingQueryError<crate::fact::FactQueryError> {
    crate::compilation::binder::semantic_contract_binding_error(
        context,
        SemanticQueryViolation::Missing(data),
    )
}

fn bind_callable_static_constraints(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    predicates: &mut Vec<CallableContractClause>,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
    let owner =
        GenericOwnerId::try_new(owner).expect("static callable constraints have a generic owner");

    let checked =
        context.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))?;

    *diagnostics = diagnostics.merged(checked.diagnostics());

    if checked.diagnostics().has_errors() {
        return Ok(());
    }

    let callable = CallableSymbolId::try_from_any(owner.symbol())
        .expect("static clauses belong to a callable");

    let template = context.resolve_symbol_query(SymbolQueryRequest::<
        bray_symbols::CallableContractTemplateQuery,
    >::new(callable))?;

    let bray_symbols::CallableContractTemplate::Source(source) = template.value() else {
        panic!("source static clauses retain their source template");
    };

    let expressions = source
        .expressions()
        .iter()
        .filter(|expression| {
            expression.kind() == bray_symbols::DeclarationPredicateClauseKind::Static
        })
        .collect::<Vec<_>>();

    assert_eq!(
        expressions.len(),
        checked.value().constraints().len(),
        "static clauses retain each generic constraint identity"
    );

    for (constraint, expression) in checked.value().constraints().iter().zip(expressions) {
        let ordinal = expression.ordinal();

        let clause = match constraint.kind() {
            bray_symbols::CheckedConstraintKind::TraitSatisfaction {
                subject,
                application,
            } => CallableContractClause::trait_satisfaction(ordinal, subject, application),
            bray_symbols::CheckedConstraintKind::Predicate(predicate) => {
                CallableContractClause::new(ordinal, CallableContractClauseKind::Static, predicate)
            }
            // Type equality is enforced by the owning generic constraint, without a value predicate.
            bray_symbols::CheckedConstraintKind::TypeEquality { .. } => continue,
        };

        predicates.push(clause);
    }

    Ok(())
}

pub(in crate::compilation) fn direct_contract_clauses(
    root: SyntaxNodeView<'_>,
) -> Vec<ContractClauseSyntax> {
    let mut clauses = Vec::new();

    walk_direct_child_nodes(&root, |node| {
        let clause = match node.kind() {
            SyntaxKind::RequiresClause => node
                .cast::<RequiresClauseSyntax>()
                .map(ContractClauseSyntax::Requires),
            SyntaxKind::EnsuresClause => node
                .cast::<EnsuresClauseSyntax>()
                .map(ContractClauseSyntax::Ensures),
            SyntaxKind::WithClause => Some(ContractClauseSyntax::With),
            SyntaxKind::UsesClause => node
                .cast::<UsesClauseSyntax>()
                .map(ContractClauseSyntax::Uses),
            _ => None,
        };

        match clause {
            Some(clause) => {
                clauses.push(clause);

                SyntaxWalkControl::Continue
            }
            None => SyntaxWalkControl::Continue,
        }
    });

    clauses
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
        compilation, compilation_with_options, diagnostic_kinds, only_call_selection,
        source_callable_body_key, source_function, TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE,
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

        assert!(
            !contracts.diagnostics().has_errors(),
            "{:?}",
            contracts.diagnostics()
        );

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
            predicates[0]
                .condition()
                .expect("fixture `condition` call must succeed"),
            2,
        )
        .expect("fixture `bray_checker::execution_condition_from_type_term` call must succeed");

        let bray_checker::ExecutionConditionKind::Operation(
            bray_bound_tree::BoundOperator::LogicalAnd,
            operands,
        ) = condition.kind()
        else {
            panic!("the contract retains its conjunction");
        };

        assert_eq!(operands.len(), 2);

        assert!(!matches!(
            operands[0].kind(),
            bray_checker::ExecutionConditionKind::Trusted(_)
        ));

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
            &[DiagnosticArg::referenced_name(bray_testing::diagnostic_name("foreign_call"))]
        );

        assert!(diagnostic.primary_span().is_some());

        assert_goal_state_diagnostic_kind(
            contracts.diagnostics(),
            DiagnosticKind::CheckingUndeclaredTrustedCapability,
        );
    }

    #[test]
    fn callable_value_invocations_preserve_implementation_and_boundary_authority() {
        for (abi, declaration, expected) in [
            ("", "", None),
            (
                "",
                "uses(raw_memory)",
                Some(DiagnosticKind::CheckingUnusedTrustedCapability),
            ),
            ("@abi(c)", "uses(foreign_call)", None),
            (
                "@abi(c)",
                "",
                Some(DiagnosticKind::CheckingUndeclaredTrustedCapability),
            ),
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
        let compilation = compilation(r#"
            trusted module app;

            trusted func unused()
                uses(foreign_call) {}
        "#);

        let contracts = callable_contracts(&compilation, "unused");

        assert_eq!(
            diagnostic_kinds(contracts.diagnostics()),
            [DiagnosticKind::CheckingUnusedTrustedCapability]
        );

        assert_goal_state_diagnostic_kind(
            contracts.diagnostics(),
            DiagnosticKind::CheckingUnusedTrustedCapability,
        );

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
        let compilation = compilation(r#"
            module app;

            func ordinary()
                uses(foreign_call) {}
        "#);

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

        assert_goal_state_diagnostic_kind(
            contracts.diagnostics(),
            DiagnosticKind::CheckingUndeclaredTrustedCapability,
        );

        let diagnostic = bray_testing::single_diagnostic(contracts.diagnostics());

        assert_eq!(diagnostic.related_locations().len(), 2);

        assert!(
            diagnostic.related_locations().iter().all(|related| {
                related.kind() == DiagnosticRelatedLocationKind::RequirementOrigin
            })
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

        assert!(compilation.semantic_diagnostics().iter().any(|diagnostic| {
            diagnostic.kind() == DiagnosticKind::CheckingUndeclaredTrustedCapability
        }));
    }

    #[test]
    fn wrappers_do_not_inherit_callee_implementation_capabilities() {
        let compilation = compilation(TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE);

        let contracts = callable_contracts(&compilation, "outer");

        assert!(contracts.diagnostics().is_empty());
    }

    #[test]
    fn callable_contracts_retain_checked_predicate_dependencies() {
        let compilation = compilation(r#"
            module app;

            func checked(pos value: bool)
                requires(value) {}
        "#);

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

        let invocation = values.dependency_contract_template_data(
            contracts
                .value()
                .invocation_behavior()
                .dependency_contract(),
        );

        let deferred = contracts
            .value()
            .deferred_execution_behavior()
            .unwrap_or_else(|| panic!("async callable must publish deferred behavior"));

        let deferred = values.dependency_contract_template_data(deferred.dependency_contract());

        assert!(
            contracts.diagnostics().is_empty(),
            "{:#?}",
            contracts.diagnostics()
        );

        assert!(invocation.requirements().is_empty());
        assert_eq!(deferred.requirements().len(), 1);
    }

    #[test]
    fn execution_predicates_apply_to_the_phase_that_executes_the_body() {
        let compilation = compilation(r#"
            module app;

            func synchronous()
                requires(blocking_execution()) {}

            async func asynchronous()
                requires(blocking_execution()) {}
        "#);

        let synchronous = callable_contracts(&compilation, "synchronous");
        let asynchronous = callable_contracts(&compilation, "asynchronous");

        assert_execution_requirement(
            &compilation,
            synchronous.value().invocation_behavior(),
            ImplementationHook::BlockingExecution,
        );

        assert!(synchronous.value().deferred_execution_behavior().is_none());

        assert!(
            asynchronous
                .value()
                .invocation_behavior()
                .execution_requirements()
                .is_empty()
        );

        let deferred = asynchronous
            .value()
            .deferred_execution_behavior()
            .unwrap_or_else(|| panic!("async callable must publish deferred behavior"));

        assert_execution_requirement(
            &compilation,
            deferred,
            ImplementationHook::BlockingExecution,
        );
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
        let compilation = compilation(r#"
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
        "#);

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

        assert_eq!(
            precondition.kind(),
            DeclarationPredicateClauseKind::Requires
        );

        assert_eq!(
            postcondition.kind(),
            DeclarationPredicateClauseKind::Ensures
        );
    }

    #[test]
    fn callable_contract_predicates_must_be_boolean() {
        let compilation = compilation(r#"
            module app;

            func checked()
                requires(1) {}
        "#);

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
    ) -> Arc<
        bray_diagnostics::DiagnosticResult<
            <CallableContractsQuery as bray_symbols::SymbolQueryContract>::Value,
        >,
    > {
        let function = source_function(compilation, name);

        let binding_context = compilation
            .binding_context(&compilation.state.cancellation)
            .unwrap_or_else(|error| panic!("binder queries must be available: {error:?}"));

        binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(
                CallableSymbolId::from(function),
            ))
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
                assert_goal_state_diagnostic_kind(
                    diagnostics,
                    DiagnosticKind::BindingWrongNameKind,
                );
            }
        }
    }
}
