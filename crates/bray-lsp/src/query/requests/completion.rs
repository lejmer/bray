use super::QueryError;
use super::presentation::{declaration_label, source, symbol_completion_kind};
use crate::model::{CompletionItem, CompletionItemData, DeclarationReference, MarkupContent, Position};
use crate::workspace::{DocumentSnapshot, offset_for_position};
use bray_bound_tree::BoundBlockItem;
use bray_compilation::{CancellationToken, CompletionCandidate, CompletionPosition, QueryPriority};
use bray_declarations::DeclarationTable;
use bray_source::{SourceIdentity, SourceSnapshot, TextSize};
use bray_symbols::{LocalScopeBoundary, LocalScopeId, LocalSymbolSnapshot, SymbolGraph, SymbolKind};
use std::collections::{BTreeMap, BTreeSet};

use bray_tooling::format_semantic_type;

pub(super) fn completion(
    document: &DocumentSnapshot,
    position: Position,
    cancellation: &CancellationToken,
) -> Result<Vec<CompletionItem>, QueryError> {
    let source = source(document)?;
    let compilation = document.compilation.as_ref();
    let offset = compilation.completion_offset(document.source_id, offset_for_position(source, position)?);
    let mut items = Items::new(document)?;

    // After the `.` of a member access, only the receiver's members apply.
    if let Some(members) = compilation.member_completion_candidates_at(
        document.source_id,
        offset,
        cancellation,
        QueryPriority::Interactive,
    )? {
        for member in &members {
            items.candidate(member, SortGroup::Specific);
        }

        return Ok(items.finish());
    }

    let position =
        compilation.completion_position_at(document.source_id, offset, cancellation, QueryPriority::Interactive)?;

    for keyword in position.keywords() {
        items.keyword(keyword);
    }

    if matches!(position, CompletionPosition::Keywords(_)) {
        return Ok(items.finish());
    }

    if let CompletionPosition::Pattern(candidates) | CompletionPosition::Argument(candidates) = &position {
        for candidate in candidates {
            items.candidate(candidate, SortGroup::Specific);
        }
    }

    for candidate in
        compilation.completion_candidates_at(document.source_id, offset, cancellation, QueryPriority::Interactive)?
    {
        let accepted = match position {
            CompletionPosition::Any | CompletionPosition::Expression(_) | CompletionPosition::Argument(_) => true,
            CompletionPosition::Keywords(_) => false,
            CompletionPosition::Type => names_type(candidate.kind()),
            // A pattern names a variant through its union, its module, or the subject itself.
            CompletionPosition::Pattern(_) => matches!(candidate.kind(), SymbolKind::Module | SymbolKind::Union),
        };

        if accepted {
            items.candidate(&candidate, SortGroup::Scope);
        }
    }

    // Local names are values, which a type or a pattern cannot name.
    if matches!(position, CompletionPosition::Type | CompletionPosition::Pattern(_)) {
        return Ok(items.finish());
    }

    let Some(unit) = compilation.bound_unit_at(document.source_id, offset, cancellation, QueryPriority::Interactive)?
    else {
        return Ok(items.finish());
    };

    let locals = unit.value().local_symbols();
    let visible_scopes = visible_local_scopes(source, locals, offset);
    let depth = |scope| visible_scopes.iter().position(|visible| *visible == scope);

    let declared_before = |key: &bray_symbols::LocalSymbolKey| {
        key.anchors()
            .first()
            .is_some_and(|anchor| anchor.full_text_range(source).start() <= offset)
    };

    let binding_types = compilation
        .local_binding_types_at(document.source_id, offset, cancellation, QueryPriority::Interactive)?
        .into_iter()
        .collect::<BTreeMap<_, _>>();

    let values = compilation.semantic_value_store()?;
    let symbols = compilation.symbol_graph()?;

    // A binding is not visible in its own initializer, which the cursor may still be in.
    let tree = unit.value().tree();

    let initializing = tree
        .blocks()
        .flat_map(|(_, block)| block.items())
        .filter_map(|item| match item {
            BoundBlockItem::LocalBinding(binding) => Some(binding),
            BoundBlockItem::LocalConstant(_) | BoundBlockItem::Expression(_) => None,
        })
        .filter(|binding| {
            tree.expression(binding.initializer()).is_some_and(|initializer| {
                let range = initializer.origin().source_anchor().text_range(source);

                range.start() <= offset && offset <= range.end()
            })
        })
        .flat_map(|binding| binding.bindings().iter().copied())
        .collect::<BTreeSet<_>>();

    for binding in locals.bindings() {
        if let Some(depth) = depth(binding.scope())
            && declared_before(binding.key())
            && !initializing.contains(&binding.id())
        {
            let ty = binding_types
                .get(&binding.id())
                .and_then(|ty| format_semantic_type(values, symbols, *ty));

            items.local(binding.name().as_str(), SymbolKind::LocalBinding, ty, depth);
        }
    }

    for constant in locals.constants() {
        if let Some(depth) = depth(constant.scope())
            && declared_before(constant.key())
        {
            items.local(constant.name().as_str(), SymbolKind::LocalConstant, None, depth);
        }
    }

    for parameter in locals.anonymous_parameters() {
        if let Some(depth) = depth(parameter.scope()) {
            items.local(parameter.name().as_str(), SymbolKind::AnonymousCallableParameter, None, depth);
        }
    }

    Ok(items.finish())
}

/// Adds the documentation comments of the declaration a completion item names.
pub(super) fn resolve_completion(document: &DocumentSnapshot, mut item: CompletionItem) -> CompletionItem {
    let compilation = document.compilation.as_ref();

    // A declaration in a source that changed since the completion no longer starts at the recorded offset.
    item.documentation = item
        .data
        .declaration
        .and_then(|declaration| {
            let source = compilation
                .sources()
                .latest_for_identity(SourceIdentity::new(declaration.source))
                .filter(|source| source.version().raw() == declaration.version)?;

            compilation.declaration_documentation(source.source_id(), TextSize::new(declaration.offset))
        })
        .map(|value| MarkupContent { kind: "markdown", value });

    item
}

/// Completion items in the order an editor shows them: the group first, then the scope distance, then the label.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum SortGroup {
    /// What the position asks for in particular: a receiver's members, a pattern's variants or argument names.
    Specific,
    /// Local names, innermost scope first.
    Local,
    /// Members of the enclosing declarations, innermost first, and then modules.
    Scope,
    Keyword,
}

struct Entry {
    kind: u32,
    detail: Option<String>,
    group: SortGroup,
    distance: usize,
    declaration: Option<DeclarationReference>,
}

/// Completion items by label. The first item added for a label wins.
struct Items<'a> {
    document: &'a DocumentSnapshot,
    graph: &'a SymbolGraph,
    declarations: &'a DeclarationTable,
    entries: BTreeMap<String, Entry>,
}

impl<'a> Items<'a> {
    fn new(document: &'a DocumentSnapshot) -> Result<Self, QueryError> {
        Ok(Self {
            document,
            graph: document.compilation.symbol_graph()?,
            declarations: document.compilation.product_source_graph()?.declarations(),
            entries: BTreeMap::new(),
        })
    }

    fn candidate(&mut self, candidate: &CompletionCandidate, group: SortGroup) {
        let Self { document, graph, declarations, entries } = self;

        entries.entry(candidate.name().to_owned()).or_insert_with(|| {
            let declaration = candidate.symbol().and_then(|symbol| {
                let record = declarations.declaration(graph.symbol_declaration(symbol)?)?;

                Some((document.compilation.source(record.source_id())?, record))
            });

            Entry {
                kind: symbol_completion_kind(candidate.kind()),
                detail: Some(declaration.map_or_else(
                    || candidate.kind().as_str().to_owned(),
                    |(source, record)| signature(&declaration_label(source, record)),
                )),
                group,
                distance: candidate.distance(),
                declaration: declaration.map(|(source, record)| DeclarationReference {
                    source: source.identity().raw(),
                    version: source.version().raw(),
                    offset: record.span().resolve(source).start().into(),
                }),
            }
        });
    }

    fn local(&mut self, name: &str, kind: SymbolKind, ty: Option<String>, depth: usize) {
        self.entries.entry(name.to_owned()).or_insert_with(|| Entry {
            kind: symbol_completion_kind(kind),
            detail: Some(ty.unwrap_or_else(|| kind.as_str().to_owned())),
            group: SortGroup::Local,
            distance: depth,
            declaration: None,
        });
    }

    fn keyword(&mut self, keyword: &str) {
        self.entries.entry(keyword.to_owned()).or_insert(Entry {
            kind: KEYWORD_COMPLETION_KIND,
            detail: Some("keyword".to_owned()),
            group: SortGroup::Keyword,
            distance: 0,
            declaration: None,
        });
    }

    fn finish(self) -> Vec<CompletionItem> {
        self.entries
            .into_iter()
            .map(|(label, entry)| CompletionItem {
                sort_text: format!("{}{:04}{label}", entry.group as u8, entry.distance),
                label,
                kind: entry.kind,
                detail: entry.detail,
                documentation: None,
                data: CompletionItemData {
                    uri: self.document.uri.clone(),
                    declaration: entry.declaration,
                },
            })
            .collect()
    }
}

/// Puts a declaration's text on one line.
fn signature(label: &str) -> String {
    label.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The LSP completion item kind of a keyword.
const KEYWORD_COMPLETION_KIND: u32 = 14;

/// Returns whether a symbol of `kind` names a type, a type parameter or a module, which a type position accepts.
const fn names_type(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::Module
            | SymbolKind::Struct
            | SymbolKind::Union
            | SymbolKind::Trait
            | SymbolKind::GenericTypeParameter
            | SymbolKind::InherentTypeMember
            | SymbolKind::TraitTypeMember
    )
}

/// Returns the local scopes visible at `offset`, innermost first.
fn visible_local_scopes(source: &SourceSnapshot, locals: &LocalSymbolSnapshot, offset: TextSize) -> Vec<LocalScopeId> {
    let innermost = locals
        .scopes()
        .iter()
        .filter(|scope| {
            let anchor = scope.syntax_anchor();
            let range = anchor.full_text_range(source);

            // A block starts after its opening brace.
            let started = match scope.boundary() {
                LocalScopeBoundary::Block => anchor.text_range(source).start() < offset,
                LocalScopeBoundary::Root
                | LocalScopeBoundary::Callable
                | LocalScopeBoundary::PatternArm
                | LocalScopeBoundary::Contract => range.start() <= offset,
            };

            started && offset <= range.end()
        })
        .min_by_key(|scope| scope.syntax_anchor().full_text_range(source).len())
        .map(|scope| scope.id());

    let mut visible = Vec::new();
    let mut current = innermost;

    while let Some(scope_id) = current {
        let Some(scope) = locals.scope(scope_id) else {
            break;
        };

        visible.push(scope_id);
        current = scope.parent();
    }

    visible
}
