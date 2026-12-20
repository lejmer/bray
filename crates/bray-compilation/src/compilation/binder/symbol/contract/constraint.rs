use std::collections::BTreeMap;

use bray_binder::{BindingQueryContext, BindingQueryError, PredicateClauseBindingContext, SymbolQueryProvider};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CheckedConstraint, GenericConstraintSet, GenericConstraintsQuery, GenericDeclarationTemplateQuery,
    GenericOwnerId, GenericTypeConstraintsQuery, SymbolQueryContract, SymbolQueryRequest,
};
use bray_syntax::{ExpressionSyntax, SyntaxWalkControl, WithClauseSyntax, syntax_node_view, walk_direct_child_nodes};

use super::super::binding::CompilationSymbolQueryEvaluator;
use super::super::cache::CompilationSymbolSemantics;
use super::super::declaration_body::{checked_bound_predicates, checked_source_predicate_sequence};
use super::super::surface::{syntax_node_for_anchor, with_declaration_root};
use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext, semantic_contract_binding_error as binding_contract,
    symbol_query_contract_binding_error as query_contract,
};
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation, SemanticSymbolCategory};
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
    ) -> BindingQueryResult<DiagnosticResult<<GenericConstraintsQuery as SymbolQueryContract>::Value>> {
        bind_generic_constraints(context, request.symbol())
    }
}

fn bind_generic_type_constraints(
    context: &CompilationBindingContext<'_>,
    generic_owner: GenericOwnerId,
) -> BindingQueryResult<DiagnosticResult<GenericConstraintSet>> {
    let template =
        context.resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(generic_owner))?;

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
            bray_symbols::GenericConstraintTemplate::Condition { condition, subject, .. } => {
                let subject = resolve_type_template(context, subject, constraint_context(source), &mut diagnostics)?;

                CheckedConstraint::condition(source.ordinal(), *condition, subject)
            }
            bray_symbols::GenericConstraintTemplate::Source { .. } => continue,
            bray_symbols::GenericConstraintTemplate::Resolved(constraint) => {
                if matches!(constraint.kind(), bray_symbols::CheckedConstraintKind::Predicate(_)) {
                    continue;
                }

                *constraint
            }
        };

        constraints.push(constraint);
    }

    let first_ordinal =
        u32::try_from(template.value().constraints().len()).expect("a declaration has fewer than 2^32 constraints");

    let refined = crate::compilation::trait_refinement::refined_constraints(context, &constraints, first_ordinal)?;

    constraints.extend(refined);

    Ok(DiagnosticResult::new(GenericConstraintSet::new(constraints), diagnostics))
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

    let template =
        context.resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(generic_owner))?;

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
        && template
            .value()
            .constraints()
            .iter()
            .any(|constraint| matches!(constraint, bray_symbols::GenericConstraintTemplate::Source { .. }))
    {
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

    let headers =
        context.resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(generic_owner))?;

    let mut constraints = headers.value().constraints().to_vec();
    let mut diagnostics = template_diagnostics.merged(headers.diagnostics());

    for source in template.value().constraints() {
        let constraint = match source {
            bray_symbols::GenericConstraintTemplate::Source { ordinal, unit, expression } => {
                let (unit, expression) = if context.symbols.declaration_syntax_anchor(owner).is_some() {
                    (
                        syntax_node_for_anchor(context, *unit)?,
                        syntax_node_for_anchor(context, expression.syntax())?
                            .cast::<ExpressionSyntax>()
                            .expect("generic constraint template must retain an expression anchor"),
                    )
                } else {
                    let (clause, expression) = catalog_sources
                        .get(&expression.syntax())
                        .expect("catalog generic constraint must retain its declaration expression");

                    (syntax_node_view(clause), expression.clone())
                };

                let result = if context.symbols.declaration_syntax_anchor(owner).is_some() {
                    let key = context
                        .compilation()
                        .constraint_unit_key(owner, bray_declarations::SyntaxAnchor::from_node(&unit))
                        .map_err(super::super::binding::binder_error)?;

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

    Ok(DiagnosticResult::new(GenericConstraintSet::new(constraints), diagnostics))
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

    let (subject, application) =
        resolve_trait_satisfaction_templates(context, subject, application, query_context, diagnostics)?;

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

    Ok(CheckedConstraint::type_equality(constraint.ordinal(), left, right))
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
            .map_err(super::super::binding::binder_error)?;

        *diagnostics = diagnostics.merged(result.diagnostics());
        terms.insert(occurrence.key(), *result.value());
    }

    let constants =
        bray_checker::CheckedConstantTerms::try_from_terms(terms).map_err(checked_constant_terms_binding_error)?;

    bray_checker::resolve_type_expression_template(context.semantic_values, template, &constants)
        .ok_or_else(|| missing_semantic_data(query_context, SemanticDataKind::Type))
}

pub(super) fn resolve_trait_satisfaction_templates(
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
            .map_err(super::super::binding::binder_error)?;

        *diagnostics = diagnostics.merged(result.diagnostics());
        terms.insert(occurrence.key(), *result.value());
    }

    let constants =
        bray_checker::CheckedConstantTerms::try_from_terms(terms).map_err(checked_constant_terms_binding_error)?;

    let subject = bray_checker::resolve_type_expression_template(context.semantic_values, subject, &constants)
        .ok_or_else(|| missing_semantic_data(query_context.clone(), SemanticDataKind::Type))?;

    let application =
        bray_checker::resolve_trait_application_template(context.semantic_values, application, &constants)
            .ok_or_else(|| missing_semantic_data(query_context, SemanticDataKind::TraitApplication))?;

    Ok((subject, application))
}

fn checked_constant_terms_binding_error(
    cause: bray_checker::CheckedConstantTermsBuildError,
) -> BindingQueryError<crate::fact::FactQueryError> {
    panic!("checked constant terms must have unique occurrences: {cause:?}")
}

fn constraint_context(constraint: &bray_symbols::GenericConstraintTemplate) -> SemanticQueryContext {
    constraint
        .unit_syntax()
        .map(|unit| SemanticQueryContext::Source(unit.source_id()))
        .unwrap_or(SemanticQueryContext::Fact(crate::fact::CompilationFactKey::CheckDiagnostics))
}

fn missing_semantic_data(
    context: SemanticQueryContext,
    data: SemanticDataKind,
) -> BindingQueryError<crate::fact::FactQueryError> {
    crate::compilation::binder::semantic_contract_binding_error(context, SemanticQueryViolation::Missing(data))
}
