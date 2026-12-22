use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticResult, SeverityKind,
};
use bray_source::SourceSpan;
use bray_syntax::{
    BorrowsClauseSyntax, EnsuresClauseSyntax, ExecutesClauseSyntax, SyntaxKind, SyntaxNodeView, SyntaxWalkControl,
    SyntaxWalkEvent, WhenClauseSyntax, WritesClauseSyntax, walk_direct_child_nodes, walk_syntax_node,
};

use super::{DeclaredExecutionProperty, ExecutionDeclaration, ExecutionDomain, ExecutionProperty};

/// Reads execution obligations and entry domains without certifying their implementations.
///
/// The signature of a declaration states its unconditional `borrows(...)` clauses, so they are no part of the result.
pub fn declared_execution_properties(declaration: SyntaxNodeView<'_>) -> DiagnosticResult<ExecutionDeclaration> {
    let mut result = ExecutionDeclaration::default();
    let mut diagnostics = DiagnosticBag::new();
    let mut domains = vec![ExecutionDomain::default()];
    let mut assertions = Vec::new();
    let root = SyntaxAnchor::from_node(&declaration);

    // Only the body of a declared callable is checked again for each group that limits what a call keeps and changes.
    let checks_groups = !matches!(declaration.kind(), SyntaxKind::TypeExpression | SyntaxKind::LambdaExpression);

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
                    if !checks_groups && !(domain.guards.is_empty() && domain.static_guards.is_empty()) =>
                {
                    reject_access_path_clause(node, &mut diagnostics);
                }
                SyntaxKind::BorrowsClause | SyntaxKind::WritesClause if !domain.guards.is_empty() => {
                    domain
                        .access_clause
                        .get_or_insert(SourceSpan::new(node.source().source_id(), node.range()));
                }
                // The signature or the callable type, or a check of the body for each static guard, states these clauses.
                SyntaxKind::WritesClause if domain.static_guards.is_empty() => {
                    result
                        .write_set
                        .get_or_insert(SourceSpan::new(node.source().source_id(), node.range()));
                }
                // A static guard holds for some types and not others, so its group's promises hold only for those.
                SyntaxKind::WhenClause if node.cast::<WhenClauseSyntax>().is_some_and(|clause| clause.is_static()) => {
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
    let source = clause.source().source_id();

    clause
        .cast::<EnsuresClauseSyntax>()
        .into_iter()
        .flat_map(|clause| clause.expressions().collect::<Vec<_>>())
        .filter_map(|entry| entry.primary_expression()?.assertion_expressions().next())
        .map(move |assertion| SourceSpan::new(source, assertion.range()))
}

/// Returns where a declaration, a lambda or a callable type states `const`.
fn const_modifier(declaration: SyntaxNodeView<'_>) -> Option<SourceSpan> {
    let mut modifier = None;

    walk_direct_child_nodes(&declaration, |child| {
        if child.kind().is_callable_modifiers() {
            modifier = child
                .tokens()
                .find(|token| token.kind() == SyntaxKind::ConstKeyword)
                .map(|token| SourceSpan::new(child.source().source_id(), token.range()));
        }

        SyntaxWalkControl::SkipChildren
    });

    modifier
}

/// Rejects an asserted postcondition of a declaration that always completes normally there. A failed assertion would
/// break that `promise`, so the body has to establish the condition either way.
fn asserted_total_postcondition(assertion: SourceSpan, promise: SourceSpan) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::new(assertion.start().bytes()),
        DiagnosticKind::CheckingContractAssertionUnderTotal,
        SeverityKind::Error,
    )
    .with_primary_span(assertion)
    .with_label(DiagnosticLabel::primary(
        DiagnosticLabelKind::NeedlessContractAssertion,
        assertion,
    ))
    .with_label(DiagnosticLabel::secondary(DiagnosticLabelKind::TotalPromise, promise))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::RemoveAssertionUnderTotal))
}

/// Rejects the declared dependencies and write sets in a group of a lambda or a callable type.
fn reject_access_path_clause(node: SyntaxNodeView<'_>, diagnostics: &mut DiagnosticBag) {
    let keyword = node
        .cast::<BorrowsClauseSyntax>()
        .map(|clause| clause.borrows_keyword())
        .or_else(|| node.cast::<WritesClauseSyntax>().map(|clause| clause.writes_keyword()))
        .expect("the declaration walk passes only borrows and writes clauses");

    let source = SourceSpan::new(node.source().source_id(), keyword.range());

    diagnostics.add(
        Diagnostic::new(
            DiagnosticId::new(source.start().bytes()),
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
            SeverityKind::Error,
        )
        .with_primary_span(source)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidDeclaration, source))
        .with_arg(DiagnosticArg::spelling(
            bray_diagnostics::DiagnosticArgName::ReferencedName,
            bray_diagnostics::DiagnosticSnippet::from_source(node.source(), keyword.range()),
        )),
    );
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
        let source = SourceSpan::new(node.source().source_id(), token.range());
        let name = token.text(node.source().text()).unwrap_or_default();

        match ExecutionProperty::from_name(name) {
            Some(property) => properties.push(DeclaredExecutionProperty { property, source }),
            None => diagnostics.add(
                Diagnostic::new(
                    DiagnosticId::new(source.start().bytes()),
                    DiagnosticKind::CheckingUnknownExecutionProperty,
                    SeverityKind::Error,
                )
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
