use bray_bound_tree::BoundSourceAnchor;
use bray_declarations::{DeclarationKind, DeclarationName, DeclarationRecord};
use bray_source::{LineIndex, LspPosition, SourceId, SourceSnapshot, TextRange, TextSize};
use bray_symbols::SymbolKind;
use std::collections::BTreeMap;

use crate::model::{Location, Position, Range};
use crate::workspace::DocumentSnapshot;

use super::QueryError;

pub(super) fn location_for_anchor(
    lines: &mut LineIndexes,
    compilation: &bray_compilation::Compilation,
    anchor: BoundSourceAnchor,
) -> Option<Location> {
    let source = source_for_anchor(compilation, anchor).ok()?;
    let uri = source.origin().document_uri().ok().flatten()?;
    let range = lines.range(source, anchor.syntax().range())?;

    Some(Location { uri, range })
}

fn source_for_anchor(
    compilation: &bray_compilation::Compilation,
    anchor: BoundSourceAnchor,
) -> Result<&SourceSnapshot, QueryError> {
    compilation
        .source(anchor.syntax().source_id())
        .filter(|source| source.version() == anchor.source_version())
        .ok_or(QueryError::MissingSource {
            source: anchor.syntax().source_id(),
            expected_version: Some(anchor.source_version().raw()),
        })
}

pub(in crate::query) fn source(document: &DocumentSnapshot) -> Result<&SourceSnapshot, QueryError> {
    document
        .compilation
        .source(document.source_id)
        .ok_or(QueryError::MissingSource { source: document.source_id, expected_version: None })
}

/// Converts source ranges for the editor. Each source's lines are indexed once, when its first range is converted.
#[derive(Default)]
pub(in crate::query) struct LineIndexes {
    sources: BTreeMap<SourceId, LineIndex>,
}

impl LineIndexes {
    /// Returns the editor range of `range` in `source`, or `None` when it does not lie on character boundaries.
    pub(in crate::query) fn range(&mut self, source: &SourceSnapshot, range: TextRange) -> Option<Range> {
        let index = self.sources.entry(source.source_id()).or_insert_with(|| {
            LineIndex::new(source.text()).expect("a source snapshot is small enough for its offsets")
        });

        Some(Range {
            start: position(index.lsp_position(range.start())?),
            end: position(index.lsp_position(range.end())?),
        })
    }
}

const fn position(position: LspPosition) -> Position {
    Position {
        line: position.line(),
        character: position.character(),
    }
}

pub(super) fn declaration_label(source: &SourceSnapshot, declaration: &DeclarationRecord) -> String {
    let text = source.text_slice(declaration.range()).unwrap_or_default();

    text.split(['{', ';']).next().unwrap_or(text).trim().to_owned()
}

pub(super) fn declaration_name(name: Option<&DeclarationName>) -> Option<String> {
    match name? {
        DeclarationName::Identifier(name) => Some(name.clone()),
        DeclarationName::Keyword(kind) => {
            Some(kind.as_str().strip_suffix("_keyword").unwrap_or(kind.as_str()).to_owned())
        }
        DeclarationName::Path(path) => Some(path.dotted()),
        DeclarationName::Implementation(name) => {
            let subject = name.subject().dotted();

            Some(match name.trait_path() {
                Some(trait_path) => format!("{subject}: {}", trait_path.dotted()),
                None => subject,
            })
        }
    }
}

pub(super) const fn symbol_completion_kind(kind: SymbolKind) -> u32 {
    match kind {
        SymbolKind::Module => 9,
        SymbolKind::Struct | SymbolKind::Union | SymbolKind::Trait => 7,
        SymbolKind::Function
        | SymbolKind::Predicate
        | SymbolKind::CallableContract
        | SymbolKind::CallableOverload
        | SymbolKind::AnonymousCallable => 3,
        SymbolKind::CallableParameter
        | SymbolKind::PredicateParameter
        | SymbolKind::ReceiverParameter
        | SymbolKind::AnonymousCallableParameter
        | SymbolKind::GenericTypeParameter
        | SymbolKind::GenericConstParameter => 5,
        SymbolKind::Constant
        | SymbolKind::TraitConstantMember
        | SymbolKind::TraitConstantFulfillment
        | SymbolKind::LocalConstant
        | SymbolKind::StructField
        | SymbolKind::UnionPayloadField => 21,
        _ => 6,
    }
}

pub(super) fn range_covers_cursor(range: TextRange, offset: TextSize) -> bool {
    range.contains(offset) || range.end() == offset
}

pub(super) const fn declaration_symbol_kind(kind: DeclarationKind) -> u32 {
    match kind {
        DeclarationKind::Module => 2,
        DeclarationKind::Struct => 23,
        DeclarationKind::Union => 10,
        DeclarationKind::Trait => 11,
        DeclarationKind::Function | DeclarationKind::Predicate | DeclarationKind::CallableContract => 12,
        DeclarationKind::TypeCallableMember
        | DeclarationKind::TraitCallableMember
        | DeclarationKind::TypeConstructorMember
        | DeclarationKind::FinalizerMember
        | DeclarationKind::DestructorMember
        | DeclarationKind::ScopeEnterMember
        | DeclarationKind::ScopeExitMember => 6,
        DeclarationKind::StructField | DeclarationKind::UnionPayloadField => 8,
        DeclarationKind::Constant | DeclarationKind::TraitConstantMember => 14,
        _ => 13,
    }
}
