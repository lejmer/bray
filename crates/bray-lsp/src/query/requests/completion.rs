use super::QueryError;
use super::presentation::{source, symbol_completion_kind};
use crate::model::CompletionItem;
use crate::model::Position;
use crate::workspace::{DocumentSnapshot, offset_for_position};
use bray_compilation::{CancellationToken, CompletionPosition, QueryPriority};
use bray_source::TextSize;
use bray_symbols::{LocalScopeId, LocalSymbolSnapshot, SymbolKind};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn completion(
    document: &DocumentSnapshot,
    position: Position,
    cancellation: &CancellationToken,
) -> Result<Vec<CompletionItem>, QueryError> {
    let source = source(document)?;
    let offset = offset_for_position(source, position)?;
    let compilation = document.compilation.as_ref();

    // After the `.` of a member access, only the receiver's members apply.
    if let Some(members) = compilation.member_completion_candidates_at(
        document.source_id,
        offset,
        cancellation,
        QueryPriority::Interactive,
    )? {
        return Ok(completion_items(
            members
                .into_iter()
                .map(|member| {
                    (
                        member.name().to_owned(),
                        (symbol_completion_kind(member.kind()), Some(member.kind().as_str().to_owned())),
                    )
                })
                .collect(),
        ));
    }

    let position =
        compilation.completion_position_at(document.source_id, offset, cancellation, QueryPriority::Interactive)?;

    let mut items = BTreeMap::<String, (u32, Option<String>)>::new();

    for keyword in position.keywords() {
        items.insert((*keyword).to_owned(), (KEYWORD_COMPLETION_KIND, Some("keyword".to_owned())));
    }

    // Only a keyword can begin a module item or a match arm.
    if matches!(position, CompletionPosition::Item | CompletionPosition::MatchArm) {
        return Ok(completion_items(items));
    }

    let specific = match &position {
        CompletionPosition::Pattern(candidates) | CompletionPosition::Argument(candidates) => candidates.as_slice(),
        _ => &[],
    };

    for candidate in specific {
        items.entry(candidate.name().to_owned()).or_insert((
            symbol_completion_kind(candidate.kind()),
            Some(candidate.kind().as_str().to_owned()),
        ));
    }

    for candidate in
        compilation.completion_candidates_at(document.source_id, offset, cancellation, QueryPriority::Interactive)?
    {
        let accepted = match position {
            CompletionPosition::Any
            | CompletionPosition::Statement
            | CompletionPosition::Expression
            | CompletionPosition::Argument(_) => true,
            CompletionPosition::Item | CompletionPosition::MatchArm => false,
            CompletionPosition::Type => names_type(candidate.kind()),
            // A pattern names a variant through its union, its module, or the subject itself.
            CompletionPosition::Pattern(_) => matches!(candidate.kind(), SymbolKind::Module | SymbolKind::Union),
        };

        if accepted {
            items.entry(candidate.name().to_owned()).or_insert((
                symbol_completion_kind(candidate.kind()),
                Some(candidate.kind().as_str().to_owned()),
            ));
        }
    }

    // Local names are values, which a type or a pattern cannot name.
    if matches!(position, CompletionPosition::Type | CompletionPosition::Pattern(_)) {
        return Ok(completion_items(items));
    }

    let Some(unit) = compilation.bound_unit_at(document.source_id, offset, cancellation, QueryPriority::Interactive)?
    else {
        return Ok(completion_items(items));
    };

    let locals = unit.value().local_symbols();
    let visible_scopes = visible_local_scopes(locals, offset);

    for binding in locals.bindings() {
        if visible_scopes.contains(&binding.scope())
            && binding
                .key()
                .anchors()
                .first()
                .is_some_and(|anchor| anchor.full_range().start() <= offset)
        {
            let label = binding.name().as_str().to_owned();

            items
                .entry(label)
                .or_insert((6, Some(SymbolKind::LocalBinding.as_str().to_owned())));
        }
    }

    for constant in locals.constants() {
        if visible_scopes.contains(&constant.scope())
            && constant
                .key()
                .anchors()
                .first()
                .is_some_and(|anchor| anchor.full_range().start() <= offset)
        {
            let label = constant.name().as_str().to_owned();

            items
                .entry(label)
                .or_insert((21, Some(SymbolKind::LocalConstant.as_str().to_owned())));
        }
    }

    for parameter in locals.anonymous_parameters() {
        if !visible_scopes.contains(&parameter.scope()) {
            continue;
        }

        let label = parameter.name().as_str().to_owned();

        items
            .entry(label)
            .or_insert((5, Some(SymbolKind::AnonymousCallableParameter.as_str().to_owned())));
    }

    Ok(completion_items(items))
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

fn completion_items(items: BTreeMap<String, (u32, Option<String>)>) -> Vec<CompletionItem> {
    items
        .into_iter()
        .map(|(label, (kind, detail))| CompletionItem { label, kind, detail })
        .collect()
}

fn visible_local_scopes(locals: &LocalSymbolSnapshot, offset: TextSize) -> BTreeSet<LocalScopeId> {
    let innermost = locals
        .scopes()
        .iter()
        .filter(|scope| {
            let range = scope.syntax_anchor().full_range();

            range.start() <= offset && offset <= range.end() && scope.visibility_start() <= offset
        })
        .min_by_key(|scope| scope.syntax_anchor().full_range().len())
        .map(|scope| scope.id());

    let mut visible = BTreeSet::new();
    let mut current = innermost;

    while let Some(scope_id) = current {
        let Some(scope) = locals.scope(scope_id) else {
            break;
        };

        visible.insert(scope_id);
        current = scope.parent();
    }

    visible
}
