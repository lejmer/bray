use std::collections::BTreeSet;
use std::sync::Arc;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticNameKind, DiagnosticResult, DiagnosticSnippet, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{BorrowsEntry, MemberLookupResult, SymbolOrdinal};
use bray_syntax::{
    AccessExpressionSyntax, BorrowsClauseSyntax, ParameterListSyntax, SourceSyntaxNode, SyntaxNodeView,
    SyntaxWalkControl, walk_direct_child_nodes,
};

use crate::lookup::{NameReference, lookup_diagnostic};

/// Binds the inputs that the unconditional `borrows(...)` clauses of a declaration name.
///
/// Every clause limits the result, so it can keep only the inputs that all of them name. Returns `None` for a
/// declaration without a clause.
pub fn bind_borrows_clauses(
    declaration: SyntaxNodeView<'_>,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
) -> DiagnosticResult<Option<Arc<[BorrowsEntry]>>> {
    let mut diagnostics = DiagnosticBag::new();
    let mut named = None::<BTreeSet<BorrowsEntry>>;

    walk_direct_child_nodes(&declaration, |child| {
        if let Some(clause) = child.cast::<BorrowsClauseSyntax>() {
            let entries = clause
                .access_paths()
                .filter_map(|path| bind_entry(&path, has_receiver, parameters, &mut diagnostics))
                .collect::<BTreeSet<_>>();

            named = Some(match named.take() {
                Some(named) => &named & &entries,
                None => entries,
            });
        }

        SyntaxWalkControl::SkipChildren
    });

    DiagnosticResult::new(named.map(|named| named.into_iter().collect()), diagnostics)
}

fn bind_entry(
    path: &AccessExpressionSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Option<BorrowsEntry> {
    let source = path.source();

    let is_root = path.member_access_operations().next().is_none()
        && path.element_index_operations().next().is_none()
        && path.access_expressions().next().is_none();

    let (root, entry) = if let Some(token) = path.self_token() {
        (token, has_receiver.then_some(BorrowsEntry::Receiver))
    } else {
        // The parser reports a path without a root.
        let token = path.identifier_token()?;
        let name = token.text(source.text());

        let position = parameters
            .parameters()
            .position(|parameter| parameter.identifier_token().text(parameter.source().text()) == name);

        (token, position.map(|position| BorrowsEntry::Parameter(ordinal(position))))
    };

    if is_root && entry.is_some() {
        return entry;
    }

    // A part of an input and storage outside the call have no form in a signature yet.
    diagnostics.add(if entry.is_some() {
        unsupported_access_path(path)
    } else {
        let reference = NameReference::new(root.text(source.text()).unwrap_or_default(), source, root.range());

        lookup_diagnostic(&reference, DiagnosticNameKind::Value, &MemberLookupResult::<(), ()>::NotFound)
            .expect("a name that isn't found has a diagnostic")
    });

    None
}

fn ordinal(position: usize) -> SymbolOrdinal {
    SymbolOrdinal::new(u32::try_from(position).expect("a declaration has fewer than u32::MAX parameters"))
}

fn unsupported_access_path(path: &AccessExpressionSyntax) -> Diagnostic {
    let span = SourceSpan::new(path.source().source_id(), path.range());

    Diagnostic::new(
        DiagnosticId::new(span.range().start().bytes()),
        DiagnosticKind::CheckingAccessPathClauseUnsupported,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidDeclaration, span))
    .with_arg(DiagnosticArg::spelling(
        DiagnosticArgName::ReferencedName,
        DiagnosticSnippet::from_source(path.source(), path.range()),
    ))
}
