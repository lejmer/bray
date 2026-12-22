use std::collections::BTreeSet;

use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticResult, SeverityKind,
};
use bray_source::SourceSpan;
use bray_syntax::{
    EnsuresClauseSyntax, ExecutesClauseSyntax, ExpressionSyntax, SourceSyntaxNode, SyntaxKind, SyntaxNodeView,
    SyntaxWalkControl, SyntaxWalkEvent, walk_direct_child_nodes, walk_syntax_node,
};

use super::{DeclaredExecutionProperty, ExecutionDeclaration, ExecutionDomain, ExecutionProperty};

/// Reads execution obligations and entry domains without certifying their implementations.
///
/// The signature of a declaration states its unconditional `borrows(...)` clauses, so they are no part of the result. Each
/// of the `static_groups` is a `when(...)` group whose guard is a static condition.
pub fn declared_execution_properties(
    declaration: SyntaxNodeView<'_>,
    static_groups: &BTreeSet<SyntaxAnchor>,
) -> DiagnosticResult<ExecutionDeclaration> {
    let mut result = ExecutionDeclaration::default();
    let mut diagnostics = DiagnosticBag::new();
    let mut domains = vec![ExecutionDomain::default()];
    let mut assertions = Vec::new();
    let root = SyntaxAnchor::from_node(&declaration);

    walk_syntax_node(&declaration, |event| match event {
        SyntaxWalkEvent::EnterNode(node) => {
            let anchor = SyntaxAnchor::from_node(&node);

            if anchor == root {
                return SyntaxWalkControl::Continue;
            }

            let Some(domain) = domains.last_mut() else {
                return SyntaxWalkControl::Stop;
            };

            match node.kind() {
                SyntaxKind::RequiresClause if domain.guards.is_empty() => result.requirements.push(anchor),
                SyntaxKind::EnsuresClause => {
                    domain.postconditions.push(anchor);

                    let is_guarded = !domain.guards.is_empty() || !domain.static_guards.is_empty();

                    if let Some(isolation) = isolated_entries(node).next().filter(|_| is_guarded) {
                        domain.access_clause.get_or_insert(isolation);
                    }

                    assertions.extend(
                        asserted_entries(node)
                            .map(|entry| ((domain.static_guards.clone(), domain.guards.clone()), entry)),
                    );
                }
                SyntaxKind::ExecutesClause => {
                    if domain.static_guards.is_empty() {
                        result.clauses.push(anchor);
                    }

                    read_properties(node, &mut domain.properties, &mut diagnostics);
                }
                SyntaxKind::BorrowsClause | SyntaxKind::WritesClause
                    if !domain.guards.is_empty() || !domain.static_guards.is_empty() =>
                {
                    let clause = node.source().span(node.range());

                    domain.access_clause.get_or_insert(clause);

                    if node.kind() == SyntaxKind::WritesClause {
                        domain.write_set.get_or_insert(clause);
                    }
                }
                // The signature or the callable type states these clauses.
                SyntaxKind::WritesClause => {
                    result.write_set.get_or_insert(node.source().span(node.range()));
                }
                // A static guard holds for some generic arguments, so its group's promises hold only for those.
                SyntaxKind::WhenClause if static_groups.contains(&anchor) => {
                    let mut static_guards = domain.static_guards.to_vec();

                    static_guards.push(anchor);

                    let guards = domain.guards.clone();

                    domains.push(ExecutionDomain {
                        guards,
                        static_guards,
                        ..ExecutionDomain::default()
                    });

                    return SyntaxWalkControl::Continue;
                }
                SyntaxKind::WhenClause => {
                    result.clauses.push(anchor);

                    let mut guards = domain.guards.to_vec();

                    guards.push(anchor);

                    let static_guards = domain.static_guards.clone();

                    domains.push(ExecutionDomain {
                        guards,
                        static_guards,
                        ..ExecutionDomain::default()
                    });

                    return SyntaxWalkControl::Continue;
                }
                _ => {}
            }

            SyntaxWalkControl::SkipChildren
        }
        SyntaxWalkEvent::ExitNode(node)
            if node.kind() == SyntaxKind::WhenClause || SyntaxAnchor::from_node(&node) == root =>
        {
            match domains.pop() {
                Some(domain) if domain.static_guards.is_empty() => result.domains.push(domain),
                Some(domain) => result.static_domains.push(domain),
                None => {}
            }

            SyntaxWalkControl::Continue
        }
        _ => SyntaxWalkControl::Continue,
    });

    let constness = const_modifier(declaration);

    for ((static_guards, guards), entry) in assertions {
        let promise = constness.or_else(|| {
            result
                .domains
                .iter()
                .chain(&result.static_domains)
                .filter(|domain| static_guards.starts_with(&domain.static_guards) && guards.starts_with(&domain.guards))
                .flat_map(|domain| &domain.properties)
                .find(|declared| declared.property == ExecutionProperty::Total)
                .map(|declared| declared.source)
        });

        if let Some(promise) = promise {
            diagnostics.add(asserted_total_postcondition(entry, promise));
        }
    }

    DiagnosticResult::new(result, diagnostics)
}

/// Returns where an `ensures(...)` clause states an entry that is an assertion as a whole.
fn asserted_entries(clause: SyntaxNodeView<'_>) -> impl Iterator<Item = SourceSpan> {
    clause
        .cast::<EnsuresClauseSyntax>()
        .into_iter()
        .flat_map(|clause| clause.expressions().collect::<Vec<_>>())
        .filter_map(|entry| entry.primary_expression()?.assertion_expressions().next())
        .map(|assertion| assertion.source().span(assertion.range()))
}

/// Returns each `isolated(...)` condition among the entries of an `ensures(...)` clause.
fn isolated_entries(clause: SyntaxNodeView<'_>) -> impl Iterator<Item = SourceSpan> {
    clause
        .cast::<EnsuresClauseSyntax>()
        .into_iter()
        .flat_map(|clause| clause.expressions().collect::<Vec<_>>())
        .filter(ExpressionSyntax::is_isolation)
        .map(|entry| entry.source().span(entry.range()))
}

/// Returns where a declaration, a lambda or a callable type states `const`.
fn const_modifier(declaration: SyntaxNodeView<'_>) -> Option<SourceSpan> {
    let mut modifier = None;

    walk_direct_child_nodes(&declaration, |child| {
        if child.kind().is_callable_modifiers() {
            modifier = child
                .tokens()
                .find(|token| token.kind() == SyntaxKind::ConstKeyword)
                .map(|token| child.source().span(token.range()));
        }

        SyntaxWalkControl::SkipChildren
    });

    modifier
}

/// Rejects an asserted postcondition of a declaration that always completes normally there. A failed assertion would
/// break that `promise`, so the body has to establish the condition either way.
fn asserted_total_postcondition(assertion: SourceSpan, promise: SourceSpan) -> Diagnostic {
    Diagnostic::new(DiagnosticKind::CheckingContractAssertionUnderTotal, SeverityKind::Error)
        .with_primary_span(assertion)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::NeedlessContractAssertion,
            assertion,
        ))
        .with_label(DiagnosticLabel::secondary(DiagnosticLabelKind::TotalPromise, promise))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::RemoveAssertionUnderTotal))
}

fn read_properties(
    node: SyntaxNodeView<'_>,
    properties: &mut Vec<DeclaredExecutionProperty>,
    diagnostics: &mut DiagnosticBag,
) {
    let Some(clause) = node.cast::<ExecutesClauseSyntax>() else {
        return;
    };

    for syntax in clause.properties() {
        let token = syntax.identifier_token();
        let source = node.source().span(token.range());
        let name = token.text(node.source().text()).unwrap_or_default();

        match ExecutionProperty::from_name(name) {
            Some(property) => properties.push(DeclaredExecutionProperty { property, source }),
            None => diagnostics.add(
                Diagnostic::new(DiagnosticKind::CheckingUnknownExecutionProperty, SeverityKind::Error)
                    .with_primary_span(source)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidDeclaration, source))
                    .with_arg(DiagnosticArg::spelling(
                        bray_diagnostics::DiagnosticArgName::ReferencedName,
                        bray_diagnostics::DiagnosticSnippet::from_source(node.source(), token.range()),
                    )),
            ),
        }
    }
}
