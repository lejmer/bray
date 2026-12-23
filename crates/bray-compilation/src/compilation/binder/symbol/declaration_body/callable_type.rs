use std::collections::{BTreeMap, BTreeSet};

use bray_binder::{BindingQueryContext, BindingQueryError, bind_callable_type_clause};
use bray_bound_tree::{BoundUnitId, BoundUnitKey};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AccessClauses, AnySymbolId, CallableExecutionPromise, CallablePhaseBehaviors, CallableTypeData, ConstantTermId,
    PredicateDomain, PredicateSemanticSummary, SymbolName, TypeData, TypeExpressionTemplate, TypeId,
};
use bray_syntax::{SyntaxKind, SyntaxNodeView};

use super::super::clause_path::{ClauseInputs, resolve_access_clauses, resolve_group_clauses};
use super::super::contract::{
    ContractOwner, StaticGroups, static_groups, static_guard_groups, type_guard_errors, with_errors,
};
use super::clause::{ContractClauseEntries, ContractClauseEntry};

use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext};

/// Checks the contract of a callable type or a lambda and returns what each phase of a call requires and promises.
pub(in crate::compilation) fn checked_callable_type_contracts(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'_>,
    template: &TypeExpressionTemplate,
) -> BindingQueryResult<DiagnosticResult<CallablePhaseBehaviors>> {
    let constants = context
        .compilation()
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

    let header = SyntaxAnchor::from_node(&syntax);
    let contract = ContractOwner::callable_type(owner, header);
    let static_groups = static_groups(context, contract)?;
    let parameters = parameter_list(syntax);

    let mut requirements = Vec::new();
    let mut guarantees = Vec::new();
    let mut static_guarantees = BTreeMap::<_, Vec<_>>::new();
    let mut diagnostics = constants.into_parts().1;

    for clause in callable_type_clauses(syntax, &static_groups) {
        let predicates = clause_predicates(context, contract, clause.anchor, &mut diagnostics)?;

        match clause.static_group {
            Some(group) => static_guarantees.entry(group).or_default().extend(predicates),
            None if clause.is_postcondition => guarantees.extend(predicates),
            None => requirements.extend(predicates),
        }
    }

    let capabilities = super::super::contract::bind_trusted_capability_clauses(
        context,
        owner,
        super::super::contract::direct_contract_clauses(syntax)
            .into_iter()
            .filter_map(|clause| match clause {
                super::super::contract::ContractClauseSyntax::Uses(clause) => Some(clause),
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

    let (clauses, clause_diagnostics) = bray_binder::bind_access_path_clauses(
        syntax,
        false,
        callable.constness() == bray_symbols::CallableConstness::Constant,
        callable.trust() == bray_symbols::CallableTrust::Trusted,
        &parameters,
    )
    .into_parts();

    diagnostics.add_range(clause_diagnostics);

    let inputs = ClauseInputs::of_type(callable);

    let clauses =
        resolve_access_clauses(context, owner, &inputs, &AccessClauses::default(), &clauses, &mut diagnostics)?;

    let promises = ExecutionPromises {
        context,
        contract,
        owner,
        syntax,
        callable,
        clauses: &clauses,
        static_groups: &static_groups,
        guarantees: static_guarantees,
    }
    .check(&mut diagnostics)?;

    let phases = callable
        .phase_behaviors()
        .clone()
        .with_clauses(clauses)
        .with_predicates(requirements, guarantees)
        .with_execution_promises(promises)
        .with_trusted_capabilities(capabilities.value().iter().map(|capability| capability.requirement()));

    let normalized = bray_checker::normalize_numeric_phase_requirements(
        &crate::compilation::checker::CompilationCheckerContext::new(*context),
        &phases,
    )
    .map_err(crate::fact::FactQueryError::from)
    .map_err(super::super::binding::binder_error)?;

    Ok(DiagnosticResult::new(normalized.unwrap_or(phases), diagnostics))
}

/// Returns what the entries of a clause or the guard of a group say about the inputs of a call.
fn clause_predicates(
    context: &CompilationBindingContext<'_>,
    contract: ContractOwner,
    clause: SyntaxAnchor,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<Vec<PredicateSemanticSummary>> {
    let compilation = context.compilation();

    let boolean = compilation
        .target_property_type(bray_target::TargetPropertyKind::ScalarBool)
        .map_err(super::super::binding::binder_error)?;

    let clause = compilation
        .contract_clause_entries(contract.clause_key(context, clause)?, context.cancellation)
        .map_err(super::super::binding::binder_error)?;

    diagnostics.add_range(clause.result().diagnostics().iter().cloned());

    Ok(callable_clause_conditions(context, clause.result().value(), boolean)?
        .into_iter()
        .map(|(entry, term, domain)| {
            PredicateSemanticSummary::new()
                .with_condition(term, domain)
                .with_assertion(entry.message)
        })
        .collect())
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

/// What the `when(...)` groups of a callable type or a lambda promise.
struct ExecutionPromises<'a> {
    context: &'a CompilationBindingContext<'a>,
    contract: ContractOwner,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'a>,
    callable: &'a CallableTypeData,
    /// What a call can keep and change without any group.
    clauses: &'a AccessClauses,
    static_groups: &'a StaticGroups,
    /// What holds at completion in each group with a static guard, without what the groups inside it add.
    guarantees: BTreeMap<SyntaxAnchor, Vec<PredicateSemanticSummary>>,
}

impl ExecutionPromises<'_> {
    fn check(mut self, diagnostics: &mut DiagnosticBag) -> BindingQueryResult<Vec<CallableExecutionPromise>> {
        let declared = bray_checker::declared_execution_properties(self.syntax, self.static_groups);

        diagnostics.add_range(declared.diagnostics().iter().cloned());

        let guards = static_guard_groups(self.context, self.contract)?;
        let mut promises = Vec::new();

        let domains = declared.value().domains().iter().chain(declared.value().static_domains());

        for domain in domains {
            let Some(group) = domain.group() else {
                continue;
            };

            let mut entry = Vec::new();

            for guard in &domain.guards {
                entry.extend(clause_predicates(self.context, self.contract, *guard, diagnostics)?);
            }

            let clauses = match domain.access_clause {
                Some(_) => type_group_clauses(
                    self.context,
                    self.owner,
                    self.syntax,
                    self.callable,
                    self.clauses,
                    group,
                    diagnostics,
                )?,
                None => AccessClauses::default(),
            };

            let promise =
                CallableExecutionPromise::new(entry, domain.properties.iter().map(|property| property.property))
                    .with_clauses(clauses);

            let Some(static_group) = domain.static_guards.last() else {
                promises.extend((!promise.is_empty()).then_some(promise));

                continue;
            };

            // The unit of a guard without a meaning reports it.
            let Some(chain) = guards
                .iter()
                .find(|chain| chain.last().is_some_and(|(group, _)| group == static_group))
            else {
                continue;
            };

            let guarantees = if domain.guards.is_empty() {
                self.guarantees.remove(static_group).unwrap_or_default()
            } else {
                Vec::new()
            };

            let promise = promise
                .with_conditions(chain.iter().map(|(_, condition)| *condition))
                .with_guarantees(guarantees);

            promises.extend((!promise.is_empty()).then_some(promise));
        }

        Ok(promises)
    }
}

/// Returns the clauses of a callable type or a lambda where the guard of the `when(...)` group at `group` holds. They
/// allow what the `outer` clauses and each group on the way to that guard all allow.
pub(in crate::compilation) fn type_group_clauses(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    syntax: SyntaxNodeView<'_>,
    callable: &CallableTypeData,
    outer: &AccessClauses,
    group: SyntaxAnchor,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<AccessClauses> {
    let parameters = parameter_list(syntax);
    let is_constant = callable.constness() == bray_symbols::CallableConstness::Constant;
    let is_trusted = callable.trust() == bray_symbols::CallableTrust::Trusted;

    let groups =
        super::super::surface::group_access_path_clauses(syntax, group, false, is_constant, is_trusted, &parameters);

    resolve_group_clauses(context, owner, &ClauseInputs::of_type(callable), outer, groups, diagnostics)
}

/// A `requires(...)` or an `ensures(...)` clause of a callable type or a lambda.
struct CallableTypeClause {
    anchor: SyntaxAnchor,
    conditions: Vec<bray_syntax::ExpressionSyntax>,
    is_postcondition: bool,
    /// The guards on inputs of the groups around the clause, outermost first.
    guards: Vec<bray_syntax::ExpressionSyntax>,
    /// The innermost group with a static guard around the clause.
    static_group: Option<SyntaxAnchor>,
}

fn parameter_list(syntax: SyntaxNodeView<'_>) -> bray_syntax::ParameterListSyntax {
    let mut parameters = None;

    bray_syntax::walk_direct_child_nodes(&syntax, |child| {
        parameters = parameters.take().or_else(|| child.cast::<bray_syntax::ParameterListSyntax>());

        bray_syntax::SyntaxWalkControl::SkipChildren
    });

    parameters.expect("callable type has parameters")
}

/// Returns the clauses of a callable type or a lambda with conditions on a call, in source order.
fn callable_type_clauses(syntax: SyntaxNodeView<'_>, static_groups: &StaticGroups) -> Vec<CallableTypeClause> {
    fn visit(
        node: &SyntaxNodeView<'_>,
        static_groups: &StaticGroups,
        guards: &[bray_syntax::ExpressionSyntax],
        static_group: Option<SyntaxAnchor>,
        clauses: &mut Vec<CallableTypeClause>,
    ) {
        bray_syntax::walk_direct_child_nodes(node, |child| {
            let anchor = SyntaxAnchor::from_node(&child);

            if let Some(clause) = child.cast::<bray_syntax::RequiresClauseSyntax>() {
                clauses.push(CallableTypeClause {
                    anchor,
                    conditions: conditions(clause.expressions()),
                    is_postcondition: false,
                    guards: Vec::new(),
                    static_group,
                });
            } else if let Some(clause) = child.cast::<bray_syntax::EnsuresClauseSyntax>() {
                clauses.push(CallableTypeClause {
                    anchor,
                    conditions: conditions(clause.expressions()),
                    is_postcondition: true,
                    guards: guards.to_vec(),
                    static_group,
                });
            } else if let Some(group) = child.cast::<bray_syntax::WhenClauseSyntax>() {
                if static_groups.contains(&anchor) {
                    visit(&child, static_groups, guards, Some(anchor), clauses);
                } else {
                    let guards = guards.iter().cloned().chain([group.condition()]).collect::<Vec<_>>();

                    visit(&child, static_groups, &guards, static_group, clauses);
                }
            }

            bray_syntax::SyntaxWalkControl::SkipChildren
        });
    }

    let mut clauses = Vec::new();

    visit(&syntax, static_groups, &[], None, &mut clauses);

    clauses
}

/// Returns the conditions of a clause. The storage predicate `isolated` takes access paths, so it isn't one.
fn conditions(expressions: impl Iterator<Item = bray_syntax::ExpressionSyntax>) -> Vec<bray_syntax::ExpressionSyntax> {
    expressions.filter(|expression| !expression.is_isolation()).collect()
}

/// Returns the expressions of the `when` guards that the unit `bound` of the clause `clause` of
/// the callable type or anonymous callable `syntax` binds before its own entries.
pub(super) fn callable_clause_guards(
    context: &CompilationBindingContext<'_>,
    syntax: SyntaxNodeView<'_>,
    bound: &bray_bound_tree::BoundUnit,
    clause: SyntaxAnchor,
) -> BindingQueryResult<BTreeSet<bray_bound_tree::BoundExpressionId>> {
    // Which groups have a static guard depends on the units of the guards, and those have no guards of their own.
    if clause.syntax_kind() == SyntaxKind::WhenClause {
        return Ok(BTreeSet::new());
    }

    let static_groups = static_groups(context, ContractOwner::of_unit(context, bound.key()))?;

    let count = callable_type_clauses(syntax, &static_groups)
        .into_iter()
        .find(|candidate| candidate.anchor == clause)
        .map_or(0, |clause| clause.guards.len());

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

    Ok(guard_expressions)
}

/// Reconstructs only the outer callable header, before its predicate contract is established.
pub(in crate::compilation) fn callable_clause_header(
    context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
) -> BindingQueryResult<DiagnosticResult<bray_symbols::CallableTypeData>> {
    let anchor = key.callable_type_header().expect("type clause retains its callable header");

    let syntax = context
        .compilation()
        .execution_declaration_node(anchor)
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
        .execution_declaration_node(key.callable_type_header().expect("clause retains its header"))
        .map_err(bray_binder::BoundUnitBindingError::Upstream)?;

    let inputs = header
        .value()
        .parameters()
        .iter()
        .zip(parameter_list(syntax).parameters())
        .map(|(parameter, syntax)| {
            (
                SymbolName::try_new(parameter.name().as_str()).expect("checked callable parameter has a nonempty name"),
                parameter.ty(),
                SyntaxAnchor::from_node(&syntax),
            )
        })
        .collect::<Vec<_>>();

    let anchor = key.source();

    let mut errors = header.diagnostics().clone();

    let expressions = if anchor.syntax_kind() == SyntaxKind::WhenClause {
        let type_errors = type_guard_errors(context, &key)
            .map_err(crate::compilation::binder::binding_query_error)
            .map_err(bray_binder::BoundUnitBindingError::Upstream)?;

        match type_errors {
            // A guard about types has no value.
            Some(found) => {
                errors.add_range(found);

                Vec::new()
            }
            None => {
                let guard = anchor
                    .find_descendant::<bray_syntax::WhenClauseSyntax>(|anchor| context.syntax(anchor))
                    .expect("guard retains its syntax");

                vec![guard.condition()]
            }
        }
    } else {
        let static_groups = static_groups(context, ContractOwner::of_unit(context, &key))
            .map_err(crate::compilation::binder::binding_query_error)
            .map_err(bray_binder::BoundUnitBindingError::Upstream)?;

        let clause = callable_type_clauses(syntax, &static_groups)
            .into_iter()
            .find(|clause| clause.anchor == anchor)
            .expect("header owns its selected clause");

        clause.guards.into_iter().chain(clause.conditions).collect()
    };

    let (bound, _) =
        bind_callable_type_clause(context, unit, key, &inputs, Some(header.value().result()), expressions)?;

    Ok(with_errors(bound, &errors))
}

pub(in crate::compilation) fn callable_requirement_source(
    syntax: SyntaxNodeView<'_>,
    index: usize,
) -> (SyntaxAnchor, SyntaxAnchor) {
    // Only the clauses outside the groups require something, whatever the guards of the groups are.
    callable_type_clauses(syntax, &StaticGroups::new())
        .into_iter()
        .filter(|clause| !clause.is_postcondition)
        .flat_map(|clause| {
            let anchor = clause.anchor;

            clause
                .conditions
                .into_iter()
                .map(move |expression| (anchor, SyntaxAnchor::from_node(&expression)))
        })
        .nth(index)
        .expect("selected callable requirement retains its source expression")
}

/// Returns the `ensures` clauses of a callable type or a lambda, in and outside its groups.
pub(in crate::compilation) fn callable_postcondition_sources(syntax: SyntaxNodeView<'_>) -> Vec<SyntaxAnchor> {
    callable_type_clauses(syntax, &StaticGroups::new())
        .into_iter()
        .filter(|clause| clause.is_postcondition)
        .map(|clause| clause.anchor)
        .collect()
}

/// Returns the `isolated(...)` conditions of the `ensures` clauses of a declaration or a lambda that hold for every call,
/// followed by those of each `when(...)` group on the way to `group`, outermost first, and whether its author vouches for
/// each.
pub(in crate::compilation) fn isolation_postcondition_sources(
    syntax: SyntaxNodeView<'_>,
    group: Option<SyntaxAnchor>,
) -> Vec<(SyntaxAnchor, bool)> {
    let mut sources = Vec::new();
    let mut inner = Vec::new();

    bray_syntax::walk_direct_child_nodes(&syntax, |child| {
        if child.kind() == SyntaxKind::WhenClause
            && group.is_some_and(|group| child.range().contains_range(group.text_range(child.source())))
        {
            inner = isolation_postcondition_sources(child, group);
        }

        if let Some(clause) = child.cast::<bray_syntax::EnsuresClauseSyntax>() {
            sources.extend(
                clause
                    .expressions()
                    .filter(bray_syntax::ExpressionSyntax::is_isolation)
                    .map(|expression| (SyntaxAnchor::from_node(&expression), expression.is_vouched_isolation())),
            );
        }

        bray_syntax::SyntaxWalkControl::SkipChildren
    });

    sources.extend(inner);

    sources
}

/// Returns the clauses of a contract that apply together with one of them, in source order: those outside the `when`
/// groups, the groups around the clause, and what is in those groups. A group with a static guard has no condition on
/// values, so only what is in it counts.
pub(in crate::compilation) fn clauses_in_force(
    contract: SyntaxNodeView<'_>,
    static_groups: &StaticGroups,
    clause: SyntaxAnchor,
) -> Vec<SyntaxAnchor> {
    let mut clauses = Vec::new();

    bray_syntax::walk_direct_child_nodes(&contract, |child| {
        let anchor = SyntaxAnchor::from_node(&child);

        match child.kind() {
            SyntaxKind::RequiresClause | SyntaxKind::EnsuresClause => clauses.push(anchor),
            SyntaxKind::WhenClause if anchor.range().contains_range(clause.range()) => {
                if !static_groups.contains(&anchor) {
                    clauses.push(anchor);
                }

                clauses.extend(clauses_in_force(child, static_groups, clause));
            }
            _ => {}
        }

        bray_syntax::SyntaxWalkControl::SkipChildren
    });

    clauses
}
