use std::collections::BTreeSet;
use std::sync::Arc;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticNameKind, DiagnosticResult, DiagnosticSnippet, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{AccessPathRoot, MemberLookupResult, SymbolOrdinal};
use bray_syntax::{
    AccessExpressionSyntax, BorrowsClauseSyntax, ParameterListSyntax, SourceSyntaxNode, SyntaxNodeView,
    SyntaxWalkControl, WritesClauseSyntax, walk_direct_child_nodes,
};

use crate::lookup::{NameReference, lookup_diagnostic};

/// What the `borrows(...)` and `writes(...)` clauses of a declaration name, with nothing for a clause that it lacks.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccessPathClauses {
    /// The inputs whose borrows the result can keep.
    pub borrows: Option<Arc<[AccessPathRoot]>>,
    /// The storage that a call can change.
    pub writes: Option<Arc<[AccessPathRoot]>>,
}

/// Binds the unconditional `borrows(...)` and `writes(...)` clauses of a declaration.
///
/// Every clause sets a limit, so only what all clauses of one kind name is left.
pub fn bind_access_path_clauses(
    declaration: SyntaxNodeView<'_>,
    has_receiver: bool,
    is_constant: bool,
    parameters: &ParameterListSyntax,
) -> DiagnosticResult<AccessPathClauses> {
    let mut diagnostics = DiagnosticBag::new();
    let mut borrows = None;
    let mut writes = None;

    walk_direct_child_nodes(&declaration, |child| {
        let mut bind = |paths: &mut dyn Iterator<Item = AccessExpressionSyntax>, is_write, named: &mut Option<_>| {
            let entries = paths
                .filter_map(|path| bind_entry(&path, has_receiver, parameters, is_write, is_constant, &mut diagnostics))
                .collect::<BTreeSet<_>>();

            *named = Some(match named.take() {
                Some(named) => &named & &entries,
                None => entries,
            });
        };

        if let Some(clause) = child.cast::<BorrowsClauseSyntax>() {
            bind(&mut clause.access_paths(), false, &mut borrows);
        } else if let Some(clause) = child.cast::<WritesClauseSyntax>() {
            bind(&mut clause.access_paths(), true, &mut writes);
        }

        SyntaxWalkControl::SkipChildren
    });

    let shared = |named: Option<BTreeSet<_>>| named.map(|named| named.into_iter().collect());

    DiagnosticResult::new(
        AccessPathClauses { borrows: shared(borrows), writes: shared(writes) },
        diagnostics,
    )
}

fn bind_entry(
    path: &AccessExpressionSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    is_write: bool,
    is_constant: bool,
    diagnostics: &mut DiagnosticBag,
) -> Option<AccessPathRoot> {
    let source = path.source();

    let is_root = path.member_access_operations().next().is_none()
        && path.element_index_operations().next().is_none()
        && path.access_expressions().next().is_none();

    let (root, entry) = if let Some(token) = path.self_token() {
        (token, has_receiver.then_some(AccessPathRoot::Receiver))
    } else {
        // The parser reports a path without a root.
        let token = path.identifier_token()?;
        let name = token.text(source.text());

        let position = parameters
            .parameters()
            .position(|parameter| parameter.identifier_token().text(parameter.source().text()) == name);

        let root = position
            .map(|position| AccessPathRoot::Parameter(ordinal(position)))
            .or_else(|| (is_write && name == Some("external")).then_some(AccessPathRoot::External));

        (token, root)
    };

    if is_root && entry == Some(AccessPathRoot::External) && is_constant {
        diagnostics.add(constant_external_write(SourceSpan::new(source.source_id(), root.range())));

        return None;
    }

    if is_root && entry.is_some() {
        return entry;
    }

    // A part of an input has no form in a signature yet, and neither has a static.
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

fn constant_external_write(entry: SourceSpan) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::new(entry.start().bytes()),
        DiagnosticKind::CheckingConstantWritesExternal,
        SeverityKind::Error,
    )
    .with_primary_span(entry)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ConstantExternalWrite, entry))
}
