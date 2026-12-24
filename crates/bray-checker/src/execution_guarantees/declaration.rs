use std::collections::BTreeSet;

use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticResult, SeverityKind,
};
use bray_source::SourceSpan;
use bray_syntax::{
    EnsuresClauseSyntax, ExecutesClauseSyntax, ExpressionSyntax, SourceSyntaxNode, SyntaxKind, SyntaxNodeView,
    SyntaxWalkControl, walk_direct_child_nodes,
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
    let mut reader = ClauseReader {
        static_groups,
        result: ExecutionDeclaration::default(),
        assertions: Vec::new(),
        diagnostics: DiagnosticBag::new(),
    };

    reader.read_domain(declaration, ExecutionDomain::default());
    reader.reject_assertions_under_total(declaration);

    DiagnosticResult::new(reader.result, reader.diagnostics)
}

/// An asserted postcondition, with the guards of the domain that states it.
struct AssertedPostcondition {
    static_guards: Vec<SyntaxAnchor>,
    guards: Vec<SyntaxAnchor>,
    assertion: SourceSpan,
}

struct ClauseReader<'groups> {
    static_groups: &'groups BTreeSet<SyntaxAnchor>,
    result: ExecutionDeclaration,
    assertions: Vec<AssertedPostcondition>,
    diagnostics: DiagnosticBag,
}

impl ClauseReader<'_> {
    /// Reads the clauses that `owner`, a declaration or a `when(...)` group, states itself. The groups within it come
    /// before it in the result.
    fn read_domain(&mut self, owner: SyntaxNodeView<'_>, mut domain: ExecutionDomain) {
        walk_direct_child_nodes(&owner, |clause| {
            self.read_clause(clause, &mut domain);

            SyntaxWalkControl::SkipChildren
        });

        if domain.static_guards.is_empty() {
            self.result.domains.push(domain);
        } else {
            self.result.static_domains.push(domain);
        }
    }

    fn read_clause(&mut self, clause: SyntaxNodeView<'_>, domain: &mut ExecutionDomain) {
        let is_guarded = !domain.guards.is_empty() || !domain.static_guards.is_empty();

        match clause.kind() {
            SyntaxKind::RequiresClause if domain.guards.is_empty() => {
                self.result.requirements.push(SyntaxAnchor::from_node(&clause));
            }
            SyntaxKind::EnsuresClause => {
                domain.postconditions.push(SyntaxAnchor::from_node(&clause));

                if let Some(isolation) = isolated_entries(clause).next().filter(|_| is_guarded) {
                    domain.access_clause.get_or_insert(isolation);
                }

                self.assertions
                    .extend(asserted_entries(clause).map(|assertion| AssertedPostcondition {
                        static_guards: domain.static_guards.to_vec(),
                        guards: domain.guards.to_vec(),
                        assertion,
                    }));
            }
            SyntaxKind::ExecutesClause => {
                if domain.static_guards.is_empty() {
                    self.result.clauses.push(SyntaxAnchor::from_node(&clause));
                }

                read_properties(clause, &mut domain.properties, &mut self.diagnostics);
            }
            SyntaxKind::BorrowsClause | SyntaxKind::WritesClause if is_guarded => {
                let span = clause.source().span(clause.range());

                domain.access_clause.get_or_insert(span);

                if clause.kind() == SyntaxKind::WritesClause {
                    domain.write_set.get_or_insert(span);
                }
            }
            // The signature or the callable type states these clauses.
            SyntaxKind::WritesClause => {
                self.result.write_set.get_or_insert(clause.source().span(clause.range()));
            }
            SyntaxKind::WhenClause => {
                let anchor = SyntaxAnchor::from_node(&clause);

                let mut group = ExecutionDomain {
                    guards: domain.guards.to_vec(),
                    static_guards: domain.static_guards.to_vec(),
                    ..ExecutionDomain::default()
                };

                // A static guard holds for some generic arguments, so its group's promises hold only for those.
                if self.static_groups.contains(&anchor) {
                    group.static_guards.push(anchor);
                } else {
                    self.result.clauses.push(anchor);
                    group.guards.push(anchor);
                }

                self.read_domain(clause, group);
            }
            _ => {}
        }
    }

    fn reject_assertions_under_total(&mut self, declaration: SyntaxNodeView<'_>) {
        if self.assertions.is_empty() {
            return;
        }

        let constness = const_modifier(declaration);

        for asserted in &self.assertions {
            let promise = constness.or_else(|| {
                self.result
                    .domains
                    .iter()
                    .chain(&self.result.static_domains)
                    .filter(|domain| {
                        asserted.static_guards.starts_with(&domain.static_guards)
                            && asserted.guards.starts_with(&domain.guards)
                    })
                    .flat_map(|domain| &domain.properties)
                    .find(|declared| declared.property == ExecutionProperty::Total)
                    .map(|declared| declared.source)
            });

            if let Some(promise) = promise {
                self.diagnostics.add(asserted_total_postcondition(asserted.assertion, promise));
            }
        }
    }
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
