use std::sync::Arc;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticNameKind, DiagnosticResult, DiagnosticSnippet, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{AccessPath, AccessPathRoot, MemberLookupResult, StructFieldSymbolId, SymbolOrdinal};
use bray_syntax::{
    AccessExpressionSyntax, BorrowsClauseSyntax, ParameterListSyntax, SourceSyntaxNode, SyntaxNodeView,
    SyntaxWalkControl, WritesClauseSyntax, walk_direct_child_nodes,
};

use crate::lookup::{NameReference, lookup_diagnostic};

/// What the `borrows(...)` and `writes(...)` clauses of a declaration name, with nothing for a clause that it lacks.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccessPathClauses {
    /// The storage that the result can keep borrowed. The names of the fields after each root are resolved once the
    /// types of the parameters are known.
    pub borrows: Option<Arc<[ClausePath]>>,
    /// The storage that a call can change.
    pub writes: Option<Arc<[ClausePath]>>,
}

/// An entry of a clause whose fields still need the types of the parameters.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClausePath {
    root: AccessPathRoot,
    fields: Box<[ClauseField]>,
}

/// The name of a field in an entry, where the source writes it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ClauseField {
    name: String,
    span: SourceSpan,
    spelling: DiagnosticSnippet,
}

impl ClausePath {
    /// Returns the storage that the entry starts from.
    pub const fn root(&self) -> AccessPathRoot {
        self.root
    }

    /// Resolves the field names in order. `field` finds a field by name, in the value that the root reaches for the
    /// first name and in the value of the field before it for the others. The error reports a name that it doesn't
    /// find.
    pub fn resolve<E>(
        &self,
        mut field: impl FnMut(Option<StructFieldSymbolId>, &str) -> Result<Option<StructFieldSymbolId>, E>,
    ) -> Result<Result<AccessPath, Diagnostic>, E> {
        let mut fields = Vec::with_capacity(self.fields.len());

        for name in &self.fields {
            match field(fields.last().copied(), &name.name)? {
                Some(found) => fields.push(found),
                None => return Ok(Err(unknown_field(name))),
            }
        }

        Ok(Ok(AccessPath::new(self.root, fields)))
    }

    /// Whether the storage that another entry names lies within what this one names.
    fn covers(&self, other: &Self) -> bool {
        self.root == other.root
            && self.fields.len() <= other.fields.len()
            && self
                .fields
                .iter()
                .zip(&other.fields)
                .all(|(field, other)| field.name == other.name)
    }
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
        let mut bind =
            |paths: &mut dyn Iterator<Item = AccessExpressionSyntax>, is_write, named: &mut Option<Vec<ClausePath>>| {
                let entries = distinct(paths.filter_map(|path| {
                    bind_entry(&path, has_receiver, parameters, is_write, is_constant, &mut diagnostics)
                }));

                *named = Some(match named.take() {
                    Some(named) => within_both(&named, &entries),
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

    DiagnosticResult::new(
        AccessPathClauses {
            borrows: borrows.map(Into::into),
            writes: writes.map(Into::into),
        },
        diagnostics,
    )
}

/// Returns the entries that name what lies within the storage that both lists name.
fn within_both(first: &[ClausePath], second: &[ClausePath]) -> Vec<ClausePath> {
    let within = |entry: &&ClausePath, other: &[ClausePath]| other.iter().any(|other| other.covers(entry));

    distinct(
        first
            .iter()
            .filter(|entry| within(entry, second))
            .chain(second.iter().filter(|entry| within(entry, first)))
            .cloned(),
    )
}

/// Returns the entries without those that repeat an earlier one.
fn distinct(entries: impl Iterator<Item = ClausePath>) -> Vec<ClausePath> {
    let mut kept = Vec::<ClausePath>::new();

    for entry in entries {
        if !kept.iter().any(|other| other.covers(&entry) && entry.covers(other)) {
            kept.push(entry);
        }
    }

    kept
}

fn bind_entry(
    path: &AccessExpressionSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    is_write: bool,
    is_constant: bool,
    diagnostics: &mut DiagnosticBag,
) -> Option<ClausePath> {
    let source = path.source();

    let fields = path
        .member_access_operations()
        .map(|member| {
            let token = member.identifier_token()?;

            Some(ClauseField {
                name: token.text(source.text())?.to_owned(),
                span: SourceSpan::new(source.source_id(), token.range()),
                spelling: DiagnosticSnippet::from_source(source, token.range()),
            })
        })
        .collect::<Option<Box<[_]>>>();

    let is_root = path.member_access_operations().next().is_none()
        && path.element_index_operations().next().is_none()
        && path.access_expressions().next().is_none();

    // Fields of an input can follow its root. Indexes, tuple elements and grouping have no form in a clause.
    let is_field_path = path.element_index_operations().next().is_none() && path.access_expressions().next().is_none();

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

    if let (Some(root), true, Some(fields)) = (entry, is_field_path, fields)
        && (is_root || root != AccessPathRoot::External)
    {
        return Some(ClausePath { root, fields });
    }

    // A static, an index and a tuple element have no form in a clause yet.
    diagnostics.add(if entry.is_some() {
        unsupported_access_path(path)
    } else {
        let reference = NameReference::new(root.text(source.text()).unwrap_or_default(), source, root.range());

        lookup_diagnostic(&reference, DiagnosticNameKind::Value, &MemberLookupResult::<(), ()>::NotFound)
            .expect("a name that isn't found has a diagnostic")
    });

    None
}

fn unknown_field(field: &ClauseField) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::new(field.span.range().start().bytes()),
        DiagnosticKind::BindingUnresolvedName,
        SeverityKind::Error,
    )
    .with_primary_span(field.span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::NameReference, field.span))
    .with_arg(DiagnosticArg::spelling(
        DiagnosticArgName::ReferencedName,
        field.spelling.clone(),
    ))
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
