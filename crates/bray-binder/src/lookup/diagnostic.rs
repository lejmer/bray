use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticName, DiagnosticNameKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticSnippet, SeverityKind,
};
use bray_source::{SourceSnapshot, SourceSpan, TextRange};
use bray_symbols::{MemberLookupResult, SymbolName};
use bray_syntax::{PathSyntax, SourceSyntaxNode, SyntaxToken};

use super::binding::NameLookupResult;
use super::category::ResolvedName;
use crate::{BindingQueryContext, binder::Binder};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NameReference {
    text: String,
    span: SourceSpan,
    spelling: ReferenceSpelling,
}

/// Where a diagnostic finds the spelling of one name reference.
#[derive(Clone, Debug, Eq, PartialEq)]
enum ReferenceSpelling {
    /// The reference text the user wrote in Bray source.
    Source {
        snapshot: SourceSnapshot,
        range: TextRange,
    },
    /// The declared name of a symbol the reference reached.
    Declared(SymbolName),
}

impl NameReference {
    pub(crate) fn new(text: impl Into<String>, source: &SourceSnapshot, range: TextRange) -> Self {
        Self {
            text: text.into(),
            span: SourceSpan::new(source.source_id(), range),
            spelling: ReferenceSpelling::Source { snapshot: source.clone(), range },
        }
    }

    /// Creates a reference whose diagnostic names the declared symbol, anchored at `span`.
    pub(crate) fn declared(name: &SymbolName, span: SourceSpan) -> Self {
        Self {
            text: name.as_str().to_owned(),
            span,
            spelling: ReferenceSpelling::Declared(name.clone()),
        }
    }

    pub(crate) fn from_path(path: &PathSyntax, range: TextRange) -> Self {
        let source = path.source();
        let tokens = path.identifier_tokens().collect::<Vec<_>>();

        let spelling = tokens.iter().map(SyntaxToken::range).reduce(TextRange::cover).unwrap_or(range);

        Self {
            text: tokens
                .iter()
                .filter_map(|token| token.text(source.text()))
                .collect::<Vec<_>>()
                .join("."),
            span: SourceSpan::new(source.source_id(), range),
            spelling: ReferenceSpelling::Source { snapshot: source.clone(), range: spelling },
        }
    }

    /// Joins consecutive path references into one reference anchored at the first.
    pub(crate) fn joined(references: &[Self]) -> Option<Self> {
        let first = references.first()?;
        let last = references.last()?;

        let spelling = match (&first.spelling, &last.spelling) {
            (ReferenceSpelling::Source { snapshot, range }, ReferenceSpelling::Source { range: last, .. }) => {
                ReferenceSpelling::Source {
                    snapshot: snapshot.clone(),
                    range: range.cover(*last),
                }
            }
            _ => panic!("path references always come from Bray source"),
        };

        Some(Self {
            text: references.iter().map(Self::text).collect::<Vec<_>>().join("."),
            span: first.span,
            spelling,
        })
    }

    fn spelling_arg(&self) -> DiagnosticArg {
        match &self.spelling {
            ReferenceSpelling::Source { snapshot, range } => DiagnosticArg::spelling(
                DiagnosticArgName::ReferencedName,
                DiagnosticSnippet::from_source(snapshot, *range),
            ),
            ReferenceSpelling::Declared(name) => DiagnosticArg::referenced_name(DiagnosticName::of(name)),
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) const fn span(&self) -> SourceSpan {
        self.span
    }
}

pub(super) fn report_lookup_result<C, T>(
    binder: &mut Binder<'_, C>,
    reference: &NameReference,
    expected: DiagnosticNameKind,
    result: &NameLookupResult<T>,
) where
    C: BindingQueryContext + ?Sized,
{
    if let Some(diagnostic) = lookup_diagnostic(reference, expected, result) {
        binder.add_diagnostic(diagnostic);
    }
}

pub(crate) fn lookup_diagnostic<T, C>(
    reference: &NameReference,
    expected: DiagnosticNameKind,
    result: &MemberLookupResult<T, C>,
) -> Option<Diagnostic> {
    let kind = match result {
        MemberLookupResult::Found(_) => return None,
        MemberLookupResult::NotFound => DiagnosticKind::BindingUnresolvedName,
        MemberLookupResult::UndeclaredDependency => DiagnosticKind::BindingUndeclaredDependency,
        MemberLookupResult::WrongKind(_) => DiagnosticKind::BindingWrongNameKind,
        MemberLookupResult::Ambiguous(_) => DiagnosticKind::BindingAmbiguousName,
        MemberLookupResult::Inaccessible(_) => DiagnosticKind::BindingInaccessibleName,
        MemberLookupResult::Malformed(candidates) if candidates.is_empty() => return None,
        MemberLookupResult::Malformed(_) => DiagnosticKind::BindingMalformedName,
    };

    let mut diagnostic = name_diagnostic(reference, kind);

    if kind == DiagnosticKind::BindingUndeclaredDependency {
        diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::ModuleDependencyRequiresUsing));
    }

    if kind == DiagnosticKind::BindingWrongNameKind {
        diagnostic = diagnostic.with_arg(DiagnosticArg::expected_name_kind(expected));
    }

    Some(diagnostic)
}

/// Reports a name that nothing has.
pub(crate) fn unresolved_name(reference: &NameReference) -> Diagnostic {
    name_diagnostic(reference, DiagnosticKind::BindingUnresolvedName)
}

/// Reports a parameter or a local that a constant expression names, with the place that declares it. `self` has none.
pub(crate) fn runtime_value_diagnostic(reference: &NameReference, declaration: Option<SourceSpan>) -> Diagnostic {
    let diagnostic = name_diagnostic(reference, DiagnosticKind::BindingRuntimeValueInConstant)
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ConstantReadsOnlyConstants));

    match declaration {
        Some(span) => diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::FirstDeclaration,
            span,
        )),
        None => diagnostic,
    }
}

fn name_diagnostic(reference: &NameReference, kind: DiagnosticKind) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::new(reference.span().range().start().bytes()),
        kind,
        SeverityKind::Error,
    )
    .with_primary_span(reference.span())
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::NameReference, reference.span()))
    .with_arg(reference.spelling_arg())
}

pub(super) fn malformed_lookup<T>() -> NameLookupResult<T> {
    MemberLookupResult::Malformed(Box::<[ResolvedName]>::default())
}
