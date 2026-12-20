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

    if context.symbols().symbol_origin(owner.into_any()) == Some(SymbolOrigin::Source) {
        with_declaration_root(context, owner.into_any(), |root| {
            reject_static_guards(root, &mut diagnostics);

            Ok(())
        })?;
    }

    let groups = with_declaration_root(context, owner.into_any(), |root| Ok(conditional_postconditions(root)))?;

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

/// A `when(...)` group with the trait conditions of the static guards on the way to it, outermost first.
pub(in crate::compilation) type StaticGuardGroup = (
    bray_declarations::SyntaxAnchor,
    Vec<(bray_symbols::TypeId, bray_symbols::TraitApplicationId)>,
);

/// Returns, for each `when(...)` group of a declaration whose guard is a static condition, the group and the trait
/// conditions of the static guards on the way to it, outermost first. A body is checked once more for each.
pub(in crate::compilation) fn static_guard_groups(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> BindingQueryResult<Vec<StaticGuardGroup>> {
    fn visit(
        node: &SyntaxNodeView<'_>,
        guards: &mut Vec<bray_syntax::TraitSatisfactionConstraintSyntax>,
        output: &mut Vec<(
            bray_declarations::SyntaxAnchor,
            Vec<bray_syntax::TraitSatisfactionConstraintSyntax>,
        )>,
    ) {
        walk_direct_child_nodes(node, |child| {
            let Some(clause) = child.cast::<bray_syntax::WhenClauseSyntax>() else {
                return SyntaxWalkControl::SkipChildren;
            };

            let guard = clause.condition().trait_satisfaction_constraint();
            let is_static = guard.is_some();

            if let Some(guard) = guard {
                guards.push(guard);
                output.push((bray_declarations::SyntaxAnchor::from_node(&child), guards.clone()));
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
            .map(|(anchor, guards)| {
                let guards = guards
                    .into_iter()
                    .map(|guard| {
                        let subject = binder()?.bind_type_expression(guard.subject())?;

                        let application = binder()?
                            .bind_trait_application(guard.application())?
                            .value()
                            .clone()
                            .expect("a static guard names a trait");

                        let mut diagnostics = DiagnosticBag::new();

                        // The base check reports what is wrong with a guard.
                        super::constraint::resolve_trait_satisfaction_templates(
                            context,
                            subject.value(),
                            &application,
                            SemanticQueryContext::Symbol(symbol),
                            &mut diagnostics,
                        )
                    })
                    .collect::<BindingQueryResult<_>>()?;

                Ok((anchor, guards))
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

/// Rejects each guard with a static condition among the `when(...)` groups of a declaration with a body. Checking
/// can't yet verify the body against what such a group promises.
fn reject_static_guards(root: SyntaxNodeView<'_>, diagnostics: &mut DiagnosticBag) {
    /// Whether a group, or a group within it, promises how the declaration executes or what holds after it.
    fn promises_execution(group: SyntaxNodeView<'_>) -> bool {
        let mut promises = false;

        walk_direct_child_nodes(&group, |child| {
            promises = promises
                || matches!(child.kind(), SyntaxKind::EnsuresClause | SyntaxKind::ExecutesClause)
                || (child.kind() == SyntaxKind::WhenClause && promises_execution(child));

            SyntaxWalkControl::SkipChildren
        });

        promises
    }

    fn visit(clause: bray_syntax::WhenClauseSyntax, diagnostics: &mut DiagnosticBag) {
        // A body is checked against what a static guard lets it borrow and write, not yet against what it promises
        // about how it executes or what holds after it.
        if clause.is_static() && promises_execution(syntax_node_view(&clause)) {
            let condition = clause.condition();

            let source = bray_source::SourceSpan::new(
                bray_syntax::SourceSyntaxNode::source(&condition).source_id(),
                condition.range(),
            );

            diagnostics.add(
                bray_diagnostics::Diagnostic::new(
                    bray_diagnostics::DiagnosticId::new(source.start().bytes()),
                    bray_diagnostics::DiagnosticKind::CheckingStaticGuardOnBody,
                    bray_diagnostics::SeverityKind::Error,
                )
                .with_primary_span(source)
                .with_label(bray_diagnostics::DiagnosticLabel::primary(
                    bray_diagnostics::DiagnosticLabelKind::StaticGuardOnBody,
                    source,
                ))
                .with_note(bray_diagnostics::DiagnosticNote::new(
                    bray_diagnostics::DiagnosticNoteKind::PromiseWithoutStaticGuard,
                )),
            );

            return;
        }

        for nested in clause.when_clauses() {
            visit(nested, diagnostics);
        }
    }

    walk_direct_child_nodes(&root, |node| {
        if let Some(clause) = node.cast::<bray_syntax::WhenClauseSyntax>() {
            visit(clause, diagnostics);
        }

        SyntaxWalkControl::SkipChildren
    });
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
