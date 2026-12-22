use std::collections::BTreeSet;

use bray_binder::{BindingQueryContext, BindingQueryError, bind_callable_type_clause};
use bray_bound_tree::{BoundSourceAnchor, BoundUnitId, BoundUnitKey};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AccessClauses, AnySymbolId, CallablePhaseBehaviors, CallableTypeData, ConstantTermId, PredicateDomain,
    PredicateSemanticSummary, SymbolName, TypeData, TypeExpressionTemplate, TypeId,
};
use bray_syntax::{SyntaxKind, SyntaxNodeView};

use super::super::clause_path::{ClauseInputs, resolve_access_clauses, resolve_group_clauses};
use super::clause::{ContractClauseEntries, ContractClauseEntry};

use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext};

pub(in crate::compilation) fn checked_callable_type_contracts(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'_>,
    template: &TypeExpressionTemplate,
    selected_clauses: Option<&[bray_declarations::SyntaxAnchor]>,
) -> BindingQueryResult<DiagnosticResult<CallablePhaseBehaviors>> {
    let compilation = context.compilation();

    let constants = compilation
        .checked_constant_terms_for_templates_with_cancellation([template], context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let ty = bray_checker::resolve_type_expression_template(context.semantic_values(), template, constants.value());

    let Some(ty) = ty else {
        return Err(BindingQueryError::DependencyUnavailable);
    };

    let data = context.semantic_values().type_data(ty);

    let TypeData::Callable(callable) = data else {
        panic!("callable clause checking must receive a callable type");
    };

    let (parameters, mut clauses) = callable_type_clauses(syntax);

    if let Some(selected) = selected_clauses {
        clauses.retain(|(anchor, ..)| selected.contains(anchor));

        for anchor in selected {
            if anchor.syntax_kind() == bray_syntax::SyntaxKind::WhenClause {
                let guard = anchor
                    .find_descendant::<bray_syntax::WhenClauseSyntax>(context.syntax())
                    .expect("selected guard has its source syntax");

                clauses.push((*anchor, vec![guard.condition()], false, Vec::new()));
            }
        }
    }

    let mut requirements = Vec::new();
    let mut guarantees = Vec::new();
    let mut diagnostics = constants.into_parts().1;

    let boolean = compilation
        .target_property_type(bray_target::TargetPropertyKind::ScalarBool)
        .map_err(super::super::binding::binder_error)?;

    let owner_key = context.symbols().symbol_key(owner).expect("contract type has a lexical owner");
    let header = BoundSourceAnchor::new(bray_declarations::SyntaxAnchor::from_node(&syntax), syntax.source().version());

    for (clause, _, postcondition, _) in clauses {
        let key = BoundUnitKey::callable_type_clause(
            owner_key.clone(),
            header,
            BoundSourceAnchor::new(clause, syntax.source().version()),
        );

        let clause = compilation
            .contract_clause_entries(key, context.cancellation)
            .map_err(super::super::binding::binder_error)?;

        let entries = clause.result().value();

        diagnostics.add_range(clause.result().diagnostics().iter().cloned());

        for (entry, term, domain) in callable_clause_conditions(context, entries, boolean)? {
            let predicate = PredicateSemanticSummary::new()
                .with_condition(term, domain)
                .with_assertion(entry.message);

            if postcondition {
                guarantees.push(predicate);
            } else {
                requirements.push(predicate);
            }
        }
    }

    let capabilities = super::super::contract::bind_trusted_capability_clauses(
        context,
        owner,
        super::super::contract::direct_contract_clauses(syntax)
            .into_iter()
            .filter_map(|clause| match clause {
                super::super::contract::ContractClauseSyntax::Uses(clause)
                    if selected_clauses.is_none_or(|selected| {
                        selected.contains(&bray_declarations::SyntaxAnchor::from_node(&clause))
                    }) =>
                {
                    Some(clause)
                }
                _ => None,
            }),
        Some(&parameters),
    )?;

    diagnostics.add_range(capabilities.diagnostics().iter().cloned());

    super::super::contract::validate_declared_trusted_capabilities(
        context,
        callable.trust(),
        capabilities.value(),
        &mut diagnostics,
    )?;

    // A guard only adds a condition for the clauses around it.
    let (clauses, execution_promises) = if selected_clauses.is_none() {
        let (clauses, clause_diagnostics) = bray_binder::bind_access_path_clauses(
            syntax,
            false,
            callable.constness() == bray_symbols::CallableConstness::Constant,
            &parameters,
        )
        .into_parts();

        diagnostics.add_range(clause_diagnostics);

        let inputs = ClauseInputs::of_type(callable);

        let clauses =
            resolve_access_clauses(context, owner, &inputs, &AccessClauses::default(), &clauses, &mut diagnostics)?;

        let promises = checked_callable_execution_promises(context, owner, syntax, template, callable, &clauses)?;

        diagnostics.add_range(promises.diagnostics().iter().cloned());

        (clauses, promises.into_parts().0)
    } else {
        (AccessClauses::default(), Vec::new())
    };

    let phases = callable
        .phase_behaviors()
        .clone()
        .with_clauses(clauses)
        .with_predicates(requirements, guarantees)
        .with_execution_promises(execution_promises)
        .with_trusted_capabilities(capabilities.value().iter().map(|capability| capability.requirement()));

    let normalized = bray_checker::normalize_numeric_phase_requirements(
        &crate::compilation::checker::CompilationCheckerContext::new(*context),
        &phases,
    )
    .map_err(crate::fact::FactQueryError::from)
    .map_err(super::super::binding::binder_error)?;

    Ok(DiagnosticResult::new(normalized.unwrap_or(phases), diagnostics))
}

/// Returns the entries of a callable type's clause with their conditions. The guards of the `when` groups around a
/// postcondition are part of its condition.
pub(in crate::compilation) fn callable_clause_conditions<'clause>(
    context: &CompilationBindingContext<'_>,
    clause: &'clause ContractClauseEntries,
    boolean: TypeId,
) -> BindingQueryResult<Vec<(&'clause ContractClauseEntry, Option<ConstantTermId>, PredicateDomain)>> {
    let mut guards = Vec::new();
    let mut conditions = Vec::new();

    for entry in &clause.entries {
        let term = bray_checker::execution_condition_term(
            context.semantic_values(),
            &entry.condition,
            &clause.inputs,
            boolean,
        )
        .map_err(BindingQueryError::SemanticValue)?;

        if entry.guard {
            guards.push((term, entry.domain));
        } else {
            conditions.push((entry, term, entry.domain));
        }
    }

    for (_, term, domain) in &mut conditions {
        for (guard, guard_domain) in &guards {
            *term = super::super::contract::guarded_postcondition(context, *guard, *term)?;
            *domain = (*domain).max(*guard_domain);
        }
    }

    Ok(conditions)
}

fn checked_callable_execution_promises(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'_>,
    template: &TypeExpressionTemplate,
    callable: &CallableTypeData,
    outer: &AccessClauses,
) -> BindingQueryResult<DiagnosticResult<Vec<bray_symbols::CallableExecutionPromise>>> {
    let declared = bray_checker::declared_execution_properties(syntax);
    let mut diagnostics = declared.diagnostics().clone();
    let mut execution_promises = Vec::new();

    for domain in declared.value().domains().iter().filter(|domain| !domain.guards.is_empty()) {
        let checked = checked_callable_type_contracts(context, owner, syntax, template, Some(&domain.guards))?;

        diagnostics.add_range(checked.diagnostics().iter().cloned());

        let group = *domain.guards.last().expect("a guarded domain has a group");

        let clauses = match domain.access_clause {
            Some(_) => type_group_clauses(context, owner, syntax, callable, outer, group, &mut diagnostics)?,
            None => AccessClauses::default(),
        };

        if domain.properties.is_empty() && clauses.is_empty() {
            continue;
        }

        let promise = bray_symbols::CallableExecutionPromise::new(
            checked.value().invocation().predicate_requirements().iter().cloned(),
            domain.properties.iter().map(|property| property.property),
        );

        execution_promises.push(promise.with_clauses(clauses));
    }

    Ok(DiagnosticResult::new(execution_promises, diagnostics))
}

/// Returns the clauses of a callable type or a lambda where the guard of the `when(...)` group at `group` holds. They
/// allow what the `outer` clauses and each group on the way to that guard all allow.
pub(in crate::compilation) fn type_group_clauses(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'_>,
    callable: &CallableTypeData,
    outer: &AccessClauses,
    group: bray_declarations::SyntaxAnchor,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<AccessClauses> {
    let (parameters, _) = callable_type_clauses(syntax);

    let is_constant = callable.constness() == bray_symbols::CallableConstness::Constant;
    let groups = super::super::surface::group_access_path_clauses(syntax, group, false, is_constant, &parameters);

    resolve_group_clauses(context, owner, &ClauseInputs::of_type(callable), outer, groups, diagnostics)
        .map(AccessClauses::without_isolated)
}

type CallableTypeClause = (
    bray_declarations::SyntaxAnchor,
    Vec<bray_syntax::ExpressionSyntax>,
    bool,
    Vec<bray_syntax::ExpressionSyntax>,
);

fn callable_type_clauses(syntax: SyntaxNodeView<'_>) -> (bray_syntax::ParameterListSyntax, Vec<CallableTypeClause>) {
    let mut parameter_list = None;
    let mut clauses = Vec::new();

    bray_syntax::walk_direct_child_nodes(&syntax, |child| {
        if let Some(parameters) = child.cast::<bray_syntax::ParameterListSyntax>() {
            parameter_list = Some(parameters);
        } else if let Some(clause) = child.cast::<bray_syntax::RequiresClauseSyntax>() {
            clauses.push((
                bray_declarations::SyntaxAnchor::from_node(&clause),
                conditions(clause.expressions()),
                false,
                Vec::new(),
            ));
        } else if let Some(clause) = child.cast::<bray_syntax::EnsuresClauseSyntax>() {
            clauses.push(postcondition_clause(&clause, Vec::new()));
        }

        bray_syntax::SyntaxWalkControl::SkipChildren
    });

    for (guards, clause) in super::super::contract::conditional_postconditions(syntax) {
        clauses.push(postcondition_clause(
            &clause,
            guards.into_iter().map(|guard| guard.condition()).collect(),
        ));
    }

    let parameter_list = parameter_list.expect("callable type has parameters");

    (parameter_list, clauses)
}

/// Returns the conditions of a clause. The storage predicate `isolated` takes access paths, so it isn't one.
fn conditions(expressions: impl Iterator<Item = bray_syntax::ExpressionSyntax>) -> Vec<bray_syntax::ExpressionSyntax> {
    expressions
        .filter(|expression| !bray_binder::is_isolation(expression))
        .collect()
}

/// Returns an `ensures` clause with its conditions.
fn postcondition_clause(
    clause: &bray_syntax::EnsuresClauseSyntax,
    guards: Vec<bray_syntax::ExpressionSyntax>,
) -> CallableTypeClause {
    (
        bray_declarations::SyntaxAnchor::from_node(clause),
        conditions(clause.expressions()),
        true,
        guards,
    )
}

/// Returns the expressions of the `when` guards that the unit `bound` of the clause `clause` of
/// the callable type or anonymous callable `syntax` binds before its own entries.
pub(super) fn callable_clause_guards(
    syntax: SyntaxNodeView<'_>,
    bound: &bray_bound_tree::BoundUnit,
    clause: bray_declarations::SyntaxAnchor,
) -> BTreeSet<bray_bound_tree::BoundExpressionId> {
    let count = callable_type_clauses(syntax)
        .1
        .into_iter()
        .find(|(anchor, ..)| *anchor == clause)
        .map_or(0, |(.., guards)| guards.len());

    let bray_bound_tree::BoundUnitRoot::ExpressionSequence(block) = bound.root() else {
        panic!("callable type clause must retain its expression roots");
    };

    let mut pending = bound
        .view()
        .block(block)
        .expect("bound clause owns its root block")
        .items()
        .iter()
        .filter_map(|item| item.expression())
        .take(count)
        .collect::<Vec<_>>();

    let mut guard_expressions = BTreeSet::new();

    while let Some(expression) = pending.pop() {
        if guard_expressions.insert(expression) {
            pending.extend(
                bound
                    .view()
                    .expression(expression)
                    .expect("guard owns its descendants")
                    .child_expressions(),
            );
        }
    }

    guard_expressions
}

/// Reconstructs only the outer callable header, before its predicate contract is established.
pub(in crate::compilation) fn callable_clause_header(
    context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
) -> BindingQueryResult<DiagnosticResult<bray_symbols::CallableTypeData>> {
    let anchor = key.callable_type_header().expect("type clause retains its callable header");

    let syntax = context
        .compilation()
        .execution_declaration_node(anchor.syntax())
        .map_err(super::super::binding::binder_error)?;

    let owner = context
        .symbols()
        .symbol_for_key(key.declared_owner())
        .expect("type clause retains its lexical declaration");

    let template = super::super::environment::type_binder(context, owner)?.bind_callable_header(syntax)?;

    let constants = context
        .compilation()
        .checked_constant_terms_for_templates_with_cancellation([template.value()], context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    let ty =
        bray_checker::resolve_type_expression_template(context.semantic_values(), template.value(), constants.value())
            .expect("bound callable header retains its checked type constants");

    let data = context.semantic_values().type_data(ty);

    let TypeData::Callable(callable) = data else {
        panic!("callable clause header retains a callable type");
    };

    Ok(DiagnosticResult::new(
        callable.clone(),
        DiagnosticBag::merged_all([template.diagnostics(), constants.diagnostics()]),
    ))
}

/// Binds a callable-type clause as an ordinary independently analyzed semantic unit.
pub(super) fn bind_callable_clause_unit(
    context: &CompilationBindingContext<'_>,
    unit: BoundUnitId,
    key: BoundUnitKey,
) -> Result<bray_binder::BoundUnitComputation, bray_binder::BoundUnitBindingError<crate::fact::FactQueryError>> {
    let header = callable_clause_header(context, &key)
        .map_err(crate::compilation::binder::binding_query_error)
        .map_err(bray_binder::BoundUnitBindingError::Upstream)?;

    let syntax = context
        .compilation()
        .execution_declaration_node(key.callable_type_header().expect("clause retains its header").syntax())
        .map_err(bray_binder::BoundUnitBindingError::Upstream)?;

    let (parameters, clauses) = callable_type_clauses(syntax);

    let inputs = header
        .value()
        .parameters()
        .iter()
        .zip(parameters.parameters())
        .map(|(parameter, syntax)| {
            (
                SymbolName::try_new(parameter.name().as_str()).expect("checked callable parameter has a nonempty name"),
                parameter.ty(),
                bray_declarations::SyntaxAnchor::from_node(&syntax),
            )
        })
        .collect::<Vec<_>>();

    let anchor = key.source().syntax();

    let expressions = if anchor.syntax_kind() == bray_syntax::SyntaxKind::WhenClause {
        let guard = anchor
            .find_descendant::<bray_syntax::WhenClauseSyntax>(context.syntax())
            .expect("guard retains its syntax");

        vec![guard.condition()]
    } else {
        let (_, expressions, _, guards) = clauses
            .into_iter()
            .find(|(clause, ..)| *clause == anchor)
            .expect("header owns its selected clause");

        guards.into_iter().chain(expressions).collect()
    };

    let (bound, _) =
        bind_callable_type_clause(context, unit, key, &inputs, Some(header.value().result()), expressions)?;

    let (result, dependencies) = bound.into_parts();

    let (bound, diagnostics) = result.into_parts();

    Ok(bray_binder::BoundUnitComputation::new(
        DiagnosticResult::new(bound, diagnostics.merged(header.diagnostics())),
        dependencies,
    ))
}

pub(in crate::compilation) fn callable_requirement_source(
    syntax: SyntaxNodeView<'_>,
    index: usize,
) -> (bray_declarations::SyntaxAnchor, bray_declarations::SyntaxAnchor) {
    callable_type_clauses(syntax)
        .1
        .into_iter()
        .filter(|(_, _, postcondition, _)| !postcondition)
        .flat_map(|(clause, expressions, _, _)| {
            expressions
                .into_iter()
                .map(move |expression| (clause, bray_declarations::SyntaxAnchor::from_node(&expression)))
        })
        .nth(index)
        .expect("selected callable requirement retains its source expression")
}

/// Returns the `ensures` clauses of a callable type or anonymous callable.
pub(in crate::compilation) fn callable_postcondition_sources(
    syntax: SyntaxNodeView<'_>,
) -> Vec<bray_declarations::SyntaxAnchor> {
    callable_type_clauses(syntax)
        .1
        .into_iter()
        .filter(|(_, _, postcondition, _)| *postcondition)
        .map(|(clause, ..)| clause)
        .collect()
}

/// Returns the clauses of a contract that apply together with one of them, in source order: those outside the `when`
/// groups, the groups around the clause, and what is in those groups. A group with a static guard has no condition on
/// values, so only what is in it counts.
pub(in crate::compilation) fn clauses_in_force(
    contract: SyntaxNodeView<'_>,
    clause: bray_declarations::SyntaxAnchor,
) -> Vec<bray_declarations::SyntaxAnchor> {
    let mut clauses = Vec::new();

    bray_syntax::walk_direct_child_nodes(&contract, |child| {
        let anchor = bray_declarations::SyntaxAnchor::from_node(&child);

        match child.kind() {
            SyntaxKind::RequiresClause | SyntaxKind::EnsuresClause => clauses.push(anchor),
            SyntaxKind::WhenClause if anchor.range().contains_range(clause.range()) => {
                if !child
                    .cast::<bray_syntax::WhenClauseSyntax>()
                    .is_some_and(|group| group.is_static())
                {
                    clauses.push(anchor);
                }

                clauses.extend(clauses_in_force(child, clause));
            }
            _ => {}
        }

        bray_syntax::SyntaxWalkControl::SkipChildren
    });

    clauses
}
