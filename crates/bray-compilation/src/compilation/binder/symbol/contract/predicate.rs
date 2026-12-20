use bray_binder::{
    BindingError, BindingQueryContext, BindingQueryError, PredicateClauseBindingContext, SymbolQueryProvider,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CallableContractClause, CallableContractClauseKind, CallableContractsQuery,
    CallableExecutionRequirement, CallablePredicateContractsQuery, CallableSymbolId, PredicateSemanticSummary,
    SymbolOrdinal, SymbolOrigin, SymbolQueryContract, SymbolQueryRequest,
};
use bray_syntax::{
    EnsuresClauseSyntax, ExpressionSyntax, RequiresClauseSyntax, SyntaxKind, SyntaxNodeView, SyntaxWalkControl,
    UsesClauseSyntax, syntax_node_view, walk_direct_child_nodes,
};

use super::super::binding::CompilationSymbolQueryEvaluator;
use super::super::cache::CompilationSymbolSemantics;
use super::super::declaration_body::{
    CheckedSourcePredicateSequence, checked_bound_predicates, checked_source_predicate_sequence,
};
use super::super::surface::with_declaration_root;
use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext, symbol_query_contract_binding_error as query_contract,
};
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation};
use crate::fact::SymbolQueryCache;

impl CompilationSymbolQueryEvaluator<CallablePredicateContractsQuery> for CompilationSymbolSemantics {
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
        let imported = super::super::imported::imported_callable_contracts(context, address)?;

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

    let clauses = with_declaration_root(context, owner.into_any(), |root| Ok(direct_contract_clauses(root)))?;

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

    let groups = with_declaration_root(context, owner.into_any(), |root| Ok(conditional_postconditions(root)))?;

    bind_postcondition_groups(context, owner, groups, &mut predicates, &mut execution, &mut diagnostics)?;

    predicates.sort_by_key(|clause| clause.ordinal());

    // An implementation member also promises what the trait member it fulfills does. Those clauses come after its own,
    // numbered past every entry of its own contract. One that restates a clause of the trait member keeps its own.
    let inherited = crate::compilation::implementation::inherited_contract_clauses(context, owner)?;

    if !inherited.is_empty() {
        let first = own_entry_count(context, owner)?;

        for clause in inherited {
            let condition = clause.predicate().map(|predicate| predicate.condition());

            let restated = predicates
                .iter()
                .any(|own| own.kind() == clause.kind() && own.predicate().map(|own| own.condition()) == condition);

            if !restated {
                predicates.push(CallableContractClause::new(
                    SymbolOrdinal::new(first + clause.ordinal().raw()),
                    clause.kind(),
                    clause.predicate().expect("an inherited clause is a predicate"),
                ));
            }
        }
    }

    Ok(DiagnosticResult::new(predicates.into(), diagnostics))
}

/// The static conditions of a guarded promise: each pair is a type and a trait application that it must meet.
pub(in crate::compilation) type StaticGuard =
    Vec<(bray_symbols::TypeExpressionTemplate, bray_symbols::TraitApplicationTemplate)>;

/// A `when(...)` group with a static guard, and each group with a static guard on the way to it with the trait
/// condition of that guard, outermost first. The last of them is the group itself.
pub(in crate::compilation) type StaticGuardGroup = Vec<(
    bray_declarations::SyntaxAnchor,
    bray_symbols::TypeId,
    bray_symbols::TraitApplicationId,
)>;

/// Returns, for each `when(...)` group of a declaration whose guard is a static condition, the group and the trait
/// conditions of the static guards on the way to it, outermost first. A body is checked once more for each.
pub(in crate::compilation) fn static_guard_groups(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> BindingQueryResult<Vec<StaticGuardGroup>> {
    type Guards = Vec<(bray_declarations::SyntaxAnchor, bray_syntax::TraitSatisfactionConstraintSyntax)>;

    fn visit(node: &SyntaxNodeView<'_>, guards: &mut Guards, output: &mut Vec<Guards>) {
        walk_direct_child_nodes(node, |child| {
            let Some(clause) = child.cast::<bray_syntax::WhenClauseSyntax>() else {
                return SyntaxWalkControl::SkipChildren;
            };

            let guard = clause.condition().trait_satisfaction_constraint();
            let is_static = guard.is_some();

            if let Some(guard) = guard {
                guards.push((bray_declarations::SyntaxAnchor::from_node(&child), guard));
                output.push(guards.clone());
            }

            visit(&child, guards, output);

            if is_static {
                guards.pop();
            }

            SyntaxWalkControl::SkipChildren
        });
    }

    let symbol = callable.into_any();

    with_declaration_root(context, symbol, |root| {
        let mut groups = Vec::new();

        visit(&root, &mut Vec::new(), &mut groups);

        let binder = || super::super::environment::type_binder(context, symbol);

        groups
            .into_iter()
            .map(|guards| {
                guards
                    .into_iter()
                    .map(|(anchor, guard)| {
                        let subject = binder()?.bind_type_expression(guard.subject())?;

                        let application = binder()?
                            .bind_trait_application(guard.application())?
                            .value()
                            .clone()
                            .expect("a static guard names a trait");

                        let mut diagnostics = DiagnosticBag::new();

                        // The base check reports what is wrong with a guard.
                        let (subject, application) = super::constraint::resolve_trait_satisfaction_templates(
                            context,
                            subject.value(),
                            &application,
                            SemanticQueryContext::Symbol(symbol),
                            &mut diagnostics,
                        )?;

                        Ok((anchor, subject, application))
                    })
                    .collect()
            })
            .collect()
    })
}

/// Returns, for each `when(...)` group of a built-in declaration that promises `ensures(result matches ?_)` under
/// static guards, the trait conditions of those guards. The promise holds for a type that meets all of them.
pub(in crate::compilation) fn present_result_guards(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> BindingQueryResult<Vec<StaticGuard>> {
    fn visit(
        clause: bray_syntax::WhenClauseSyntax,
        guards: &mut Vec<bray_syntax::TraitSatisfactionConstraintSyntax>,
        output: &mut Vec<Vec<bray_syntax::TraitSatisfactionConstraintSyntax>>,
    ) {
        let Some(guard) = clause.condition().trait_satisfaction_constraint() else {
            return;
        };

        guards.push(guard);

        if clause.promises_present_result() {
            output.push(guards.clone());
        }

        for nested in clause.when_clauses() {
            visit(nested, guards, output);
        }

        guards.pop();
    }

    let symbol = callable.into_any();

    with_declaration_root(context, symbol, |root| {
        let mut groups = Vec::new();

        walk_direct_child_nodes(&root, |node| {
            if let Some(clause) = node.cast::<bray_syntax::WhenClauseSyntax>() {
                visit(clause, &mut Vec::new(), &mut groups);
            }

            SyntaxWalkControl::SkipChildren
        });

        let binder = || super::super::environment::type_binder(context, symbol);

        groups
            .into_iter()
            .map(|guards| {
                guards
                    .into_iter()
                    .map(|guard| {
                        let subject = binder()?.bind_type_expression(guard.subject())?;

                        let application = binder()?
                            .bind_trait_application(guard.application())?
                            .value()
                            .clone()
                            .expect("a built-in guard names a trait");

                        Ok((subject.value().clone(), application))
                    })
                    .collect()
            })
            .collect()
    })
}

/// Returns how many entries a callable's own contract has, which is one past the ordinal of its last entry.
pub(in crate::compilation) fn own_entry_count(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<u32> {
    let template =
        context.resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallableContractTemplateQuery>::new(owner))?;

    let bray_symbols::CallableContractTemplate::Source(source) = template.value() else {
        return Ok(0);
    };

    Ok(source
        .expressions()
        .iter()
        .map(|expression| expression.ordinal().raw() + 1)
        .max()
        .unwrap_or(0))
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

/// Binds `ensures(...)` clauses that hold where the guards of their ordinary groups hold, outermost first. Each promise
/// is the implication from those guards.
fn bind_postcondition_groups(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
    groups: Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)>,
    predicates: &mut Vec<CallableContractClause>,
    execution: &mut Vec<bray_symbols::CallableExecutionRequirement>,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<()> {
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
                execution,
                diagnostics,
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
            execution,
            diagnostics,
        )?;

        for post in posts {
            let predicate = post.predicate().expect("checked ensures is a predicate");
            let mut condition = predicate.condition();

            for guard in &entry {
                let guard = guard.predicate().expect("checked guard is a predicate");

                condition = guarded_postcondition(context, guard.condition(), condition)?;
            }

            let predicate = bray_symbols::PredicateSemanticSummary::new()
                .with_condition(condition, predicate.domain())
                .with_assertion(predicate.assertion());

            predicates.push(CallableContractClause::new(
                post.ordinal(),
                CallableContractClauseKind::Ensures,
                predicate,
            ));
        }
    }

    Ok(())
}

/// Returns the `ensures(...)` promises that hold where the static guards of the groups on the way to the group at
/// `group` hold, besides the declaration's own promises. A body is checked against them once more.
pub(in crate::compilation) fn static_group_predicate_clauses(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
    group: bray_declarations::SyntaxAnchor,
) -> BindingQueryResult<DiagnosticResult<Vec<CallableContractClause>>> {
    let groups = with_declaration_root(context, owner.into_any(), |root| Ok(static_group_postconditions(root, group)))?;

    let mut predicates = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    bind_postcondition_groups(context, owner, groups, &mut predicates, &mut Vec::new(), &mut diagnostics)?;

    predicates.sort_by_key(|clause| clause.ordinal());

    Ok(DiagnosticResult::new(predicates, diagnostics))
}

/// Returns the `ensures(...)` clauses within the groups with static guards on the way to the group at `group`, with
/// the guards of the ordinary groups on the way to each, outermost first.
fn static_group_postconditions(
    root: SyntaxNodeView<'_>,
    group: bray_declarations::SyntaxAnchor,
) -> Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)> {
    fn visit(
        clause: bray_syntax::WhenClauseSyntax,
        group: bray_declarations::SyntaxAnchor,
        within: bool,
        guards: &mut Vec<bray_syntax::WhenClauseSyntax>,
        output: &mut Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)>,
    ) {
        let on_the_way = clause.range().contains_range(group.range());

        if clause.is_static() {
            // Another static guard can hold without this one.
            if !on_the_way {
                return;
            }

            output.extend(clause.ensures_clauses().map(|post| (guards.clone(), post)));

            for nested in clause.when_clauses() {
                visit(nested, group, true, guards, output);
            }

            return;
        }

        // The declaration's own contract holds the promises of an ordinary group outside the static ones.
        if !within && !on_the_way {
            return;
        }

        guards.push(clause.clone());

        if within {
            output.extend(clause.ensures_clauses().map(|post| (guards.clone(), post)));
        }

        for nested in clause.when_clauses() {
            visit(nested, group, within, guards, output);
        }

        guards.pop();
    }

    let mut output = Vec::new();

    walk_direct_child_nodes(&root, |node| {
        if let Some(clause) = node.cast::<bray_syntax::WhenClauseSyntax>() {
            visit(clause, group, false, &mut Vec::new(), &mut output);
        }

        SyntaxWalkControl::SkipChildren
    });

    output
}

pub(in crate::compilation::binder::symbol) fn conditional_postconditions(
    root: SyntaxNodeView<'_>,
) -> Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)> {
    fn collect(
        clause: bray_syntax::WhenClauseSyntax,
        guards: &mut Vec<bray_syntax::WhenClauseSyntax>,
        output: &mut Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)>,
    ) {
        // A static guard holds for some types and not others, so its group is no condition on a call.
        if clause.is_static() {
            return;
        }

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

pub(in crate::compilation) fn bind_declared_execution_requirements(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<DiagnosticResult<Vec<CallableExecutionRequirement>>> {
    if context.symbols.symbol_origin(owner.into_any()) != Some(SymbolOrigin::Source) {
        return Ok(DiagnosticResult::without_diagnostics(Vec::new()));
    }

    let clauses = with_declaration_root(context, owner.into_any(), |root| Ok(direct_contract_clauses(root)))?;

    let mut requirements = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    for clause in clauses {
        let ContractClauseSyntax::Requires(clause) = clause else {
            continue;
        };

        let checked = checked_callable_predicates(context, owner.into_any(), syntax_node_view(&clause))?;

        diagnostics = diagnostics.merged(&checked.diagnostics);
        requirements.extend(checked.execution_requirements);
    }

    Ok(DiagnosticResult::new(requirements, diagnostics))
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

    let callable = CallableSymbolId::try_from_any(owner).expect("caller predicates belong to a callable");

    let template = context
        .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallableContractTemplateQuery>::new(callable))?;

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
///
/// Built-in contracts read no target facts.
pub(in crate::compilation) fn contract_target_inputs(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<bray_symbols::TargetInputs> {
    if context.symbols.symbol_origin(owner.into_any()) != Some(SymbolOrigin::Source) {
        return Ok(bray_symbols::TargetInputs::EMPTY);
    }

    let clauses = with_declaration_root(context, owner.into_any(), |root| Ok(direct_contract_clauses(root)))?;

    let groups = with_declaration_root(context, owner.into_any(), |root| Ok(conditional_postconditions(root)))?;

    let mut targets = bray_symbols::TargetInputs::EMPTY;

    let mut include = |syntax: SyntaxNodeView<'_>| -> BindingQueryResult<()> {
        let key = contract_clause_key(context, owner.into_any(), bray_declarations::SyntaxAnchor::from_node(&syntax))?;

        let compilation = context.compilation();

        let bound = compilation
            .bound_unit_with_cancellation(key.clone(), context.cancellation)
            .map_err(super::super::binding::binder_error)?;

        let semantics = compilation
            .expression_semantics_with_cancellation(key, context.cancellation)
            .map_err(super::super::binding::binder_error)?;

        let unit = compilation
            .constant_target_inputs(bound.result().value(), semantics.result().value(), context.cancellation)
            .map_err(super::super::binding::binder_error)?;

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
        .map_err(super::super::binding::binder_error)?;

    bray_bound_tree::BoundUnitKey::contract_clause(owner_key, source)
        .ok_or(BindingQueryError::Binding(BindingError::InvalidUnitKey { source, owner }))
}

/// Returns what a compiler-known type or trait requires of every value, bound from its catalog declaration.
pub(in crate::compilation) fn compiler_known_type_requirements(
    context: &CompilationBindingContext<'_>,
    declaration: AnySymbolId,
) -> BindingQueryResult<DiagnosticResult<Vec<PredicateSemanticSummary>>> {
    let clauses = with_declaration_root(context, declaration, |root| Ok(direct_contract_clauses(root)))?;

    let mut requirements = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    for clause in clauses {
        let ContractClauseSyntax::Requires(clause) = clause else {
            continue;
        };

        let (predicates, found) = checked_bound_predicates(
            context,
            declaration,
            syntax_node_view(&clause),
            clause.expressions().collect(),
            PredicateClauseBindingContext::CallableContract(CallableContractClauseKind::Requires),
        )?
        .into_parts();

        requirements.extend(predicates);
        diagnostics.add_range(found);
    }

    Ok(DiagnosticResult::new(requirements, diagnostics))
}

pub(in crate::compilation) fn direct_contract_clauses(root: SyntaxNodeView<'_>) -> Vec<ContractClauseSyntax> {
    let mut clauses = Vec::new();

    walk_direct_child_nodes(&root, |node| {
        let clause = match node.kind() {
            SyntaxKind::RequiresClause => node.cast::<RequiresClauseSyntax>().map(ContractClauseSyntax::Requires),
            SyntaxKind::EnsuresClause => node.cast::<EnsuresClauseSyntax>().map(ContractClauseSyntax::Ensures),
            SyntaxKind::WithClause => Some(ContractClauseSyntax::With),
            SyntaxKind::UsesClause => node.cast::<UsesClauseSyntax>().map(ContractClauseSyntax::Uses),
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
