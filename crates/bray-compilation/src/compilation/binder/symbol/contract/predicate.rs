use bray_binder::{BindingQueryContext, BindingQueryError, PredicateClauseBindingContext, SymbolQueryProvider};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CallableContractClause, CallableContractClauseKind, CallableExecutionRequirement,
    CallablePredicateContractsQuery, CallableSymbolId, PredicateSemanticSummary, SymbolOrdinal, SymbolOrigin,
    SymbolQueryRequest,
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
use super::guard::{ContractOwner, StaticGroups, static_groups};
use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext};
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

    let groups = guarded_postconditions(context, owner)?;

    bind_postcondition_groups(context, owner, groups, &mut predicates, &mut execution, &mut diagnostics)?;

    predicates.sort_by_key(|clause| clause.ordinal());

    // An implementation member also promises what the trait member it fulfills does, and a member that a refinement
    // restates requires what the original member does. Those clauses come after its own,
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

/// Whether a postcondition holds only where the guard of its `when(...)` group did, as [`guarded_postcondition`] writes it.
pub(in crate::compilation) fn is_guarded_postcondition(
    values: &bray_symbols::SemanticValueStore,
    condition: bray_symbols::ConstantTermId,
) -> bool {
    use bray_symbols::{ConstantBinaryOperation as Binary, ConstantTermData as Term, ConstantUnaryOperation as Unary};

    if let Term::Binary { operation: Binary::LogicalOr, left, .. } = values.constant_term_data(condition)
        && let Term::Unary { operation: Unary::LogicalNot, operand } = values.constant_term_data(*left)
    {
        matches!(
            values.constant_term_data(*operand),
            Term::Unary { operation: Unary::EntryCondition, .. }
        )
    } else {
        false
    }
}

/// Whether a callable has a postcondition that holds only where the guard of its `when(...)` group did.
pub(in crate::compilation) fn states_guarded_postcondition(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> BindingQueryResult<bool> {
    let predicates = context.resolve_symbol_query(
        SymbolQueryRequest::<bray_symbols::CallablePredicateContractsQuery>::new(callable),
    )?;

    Ok(predicates
        .value()
        .iter()
        .filter_map(|clause| clause.predicate()?.condition())
        .any(|condition| is_guarded_postcondition(context.semantic_values(), condition)))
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
    let static_groups = static_groups(context, ContractOwner::declaration(owner.into_any()))?;

    let groups = with_declaration_root(context, owner.into_any(), |root| {
        Ok(static_group_postconditions(root, &static_groups, group))
    })?;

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
    static_groups: &StaticGroups,
    group: bray_declarations::SyntaxAnchor,
) -> Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)> {
    fn visit(
        clause: bray_syntax::WhenClauseSyntax,
        static_groups: &StaticGroups,
        group: bray_declarations::SyntaxAnchor,
        within: bool,
        guards: &mut Vec<bray_syntax::WhenClauseSyntax>,
        output: &mut Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)>,
    ) {
        let on_the_way = bray_declarations::SyntaxAnchor::from_node(&clause)
            .range()
            .contains_range(group.range());

        if static_groups.contains(&bray_declarations::SyntaxAnchor::from_node(&clause)) {
            // Another static guard can hold without this one.
            if !on_the_way {
                return;
            }

            output.extend(clause.ensures_clauses().map(|post| (guards.clone(), post)));

            for nested in clause.when_clauses() {
                visit(nested, static_groups, group, true, guards, output);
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
            visit(nested, static_groups, group, within, guards, output);
        }

        guards.pop();
    }

    let mut output = Vec::new();

    walk_direct_child_nodes(&root, |node| {
        if let Some(clause) = node.cast::<bray_syntax::WhenClauseSyntax>() {
            visit(clause, static_groups, group, false, &mut Vec::new(), &mut output);
        }

        SyntaxWalkControl::SkipChildren
    });

    output
}

/// Returns the `ensures(...)` clauses in the groups of a declaration that no static guard limits, with the guards on the way
/// to each, outermost first.
fn guarded_postconditions(
    context: &CompilationBindingContext<'_>,
    owner: CallableSymbolId,
) -> BindingQueryResult<Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)>> {
    let static_groups = static_groups(context, ContractOwner::declaration(owner.into_any()))?;

    with_declaration_root(context, owner.into_any(), |root| {
        Ok(conditional_postconditions(root, &static_groups))
    })
}

fn conditional_postconditions(
    root: SyntaxNodeView<'_>,
    static_groups: &StaticGroups,
) -> Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)> {
    fn collect(
        clause: bray_syntax::WhenClauseSyntax,
        static_groups: &StaticGroups,
        guards: &mut Vec<bray_syntax::WhenClauseSyntax>,
        output: &mut Vec<(Vec<bray_syntax::WhenClauseSyntax>, EnsuresClauseSyntax)>,
    ) {
        // A static guard holds for some types and not others, so its group is no condition on a call.
        if static_groups.contains(&bray_declarations::SyntaxAnchor::from_node(&clause)) {
            return;
        }

        guards.push(clause.clone());

        output.extend(clause.ensures_clauses().map(|post| (guards.clone(), post)));

        for nested in clause.when_clauses() {
            collect(nested, static_groups, guards, output);
        }

        guards.pop();
    }

    let mut output = Vec::new();

    walk_direct_child_nodes(&root, |node| {
        if let Some(clause) = node.cast::<bray_syntax::WhenClauseSyntax>() {
            collect(clause, static_groups, &mut Vec::new(), &mut output);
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
        ContractOwner::declaration(owner).clause_key(context, bray_declarations::SyntaxAnchor::from_node(&syntax))?,
    )
}

/// Returns the target facts that a source callable's contract reads.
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

    let contract = ContractOwner::declaration(owner.into_any());
    let groups = guarded_postconditions(context, owner)?;

    let mut targets = bray_symbols::TargetInputs::EMPTY;

    let mut include = |syntax: SyntaxNodeView<'_>| -> BindingQueryResult<()> {
        let key = contract.clause_key(context, bray_declarations::SyntaxAnchor::from_node(&syntax))?;

        let unit = context
            .compilation()
            .unit_target_inputs(key, context.cancellation)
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
        ContractOwner::declaration(owner.into_any()).clause_key(context, entry.unit_syntax())?,
    )?;

    Ok(DiagnosticResult::new(
        checked.predicates.get(index).copied(),
        checked.diagnostics,
    ))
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
