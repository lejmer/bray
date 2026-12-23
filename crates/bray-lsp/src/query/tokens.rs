use std::sync::Arc;

use bray_compilation::{CancellationToken, IdentifierMeaning, QueryPriority};
use bray_declarations::{DeclarationKind, DeclarationTable};
use bray_source::{SourceSnapshot, TextRange};
use bray_symbols::SymbolKind;
use bray_syntax::SyntaxKind;

use crate::model::{Range, SemanticTokenChanges, SemanticTokens, SemanticTokensEdit};
use crate::workspace::{DocumentSnapshot, VersionTokens, text_range};

use super::requests::{LineIndexes, QueryError, source};

/// Answers a request for all tokens of a document.
///
/// The document keeps the tokens, so a repeated request for the same version does not compute them again.
pub(super) fn semantic_tokens(
    document: &DocumentSnapshot,
    cancellation: &CancellationToken,
    multiline_support: bool,
) -> Result<SemanticTokens, QueryError> {
    let current = current_tokens(document, document.tokens.last(), cancellation, multiline_support)?;

    Ok(full_answer(&current))
}

/// Answers a request for what changed since the answer named `previous`.
///
/// The answer holds all tokens when the document no longer keeps the previous ones.
pub(super) fn semantic_token_changes(
    document: &DocumentSnapshot,
    previous: &str,
    cancellation: &CancellationToken,
    multiline_support: bool,
) -> Result<SemanticTokenChanges, QueryError> {
    let last = document.tokens.last();
    let current = current_tokens(document, last.as_ref().map(Arc::clone), cancellation, multiline_support)?;

    Ok(match last.filter(|last| last.result_id() == previous) {
        Some(last) => SemanticTokenChanges::Edits {
            result_id: current.result_id(),
            edits: token_edit(&last.data, &current.data).into_iter().collect(),
        },
        None => SemanticTokenChanges::All(full_answer(&current)),
    })
}

/// Answers a request for the tokens that overlap `range`. Only the bodies that the range touches are checked.
pub(super) fn semantic_tokens_in_range(
    document: &DocumentSnapshot,
    range: Range,
    cancellation: &CancellationToken,
    multiline_support: bool,
) -> Result<SemanticTokens, QueryError> {
    let range = text_range(source(document)?, range)?;

    Ok(SemanticTokens {
        result_id: None,
        data: compute_tokens(document, range, cancellation, multiline_support)?,
    })
}

fn full_answer(tokens: &VersionTokens) -> SemanticTokens {
    SemanticTokens {
        result_id: Some(tokens.result_id()),
        data: tokens.data.to_vec(),
    }
}

/// Returns the tokens of the document's version, from `last` when it holds them.
fn current_tokens(
    document: &DocumentSnapshot,
    last: Option<Arc<VersionTokens>>,
    cancellation: &CancellationToken,
    multiline_support: bool,
) -> Result<Arc<VersionTokens>, QueryError> {
    if let Some(last) = last
        && last.revision == document.compilation_revision
    {
        return Ok(last);
    }

    let everything = source(document)?.full_range();

    let tokens = Arc::new(VersionTokens {
        // The tokens stay valid after this snapshot is dropped, so they own the revision they belong to.
        revision: document.compilation_revision.clone(),
        data: compute_tokens(document, everything, cancellation, multiline_support)?,
    });

    document.tokens.keep(&tokens);

    Ok(tokens)
}

fn compute_tokens(
    document: &DocumentSnapshot,
    range: TextRange,
    cancellation: &CancellationToken,
    multiline_support: bool,
) -> Result<Vec<u32>, QueryError> {
    let source = source(document)?;

    let syntax = document
        .compilation
        .source_unit_syntax(document.source_id)
        .ok_or(QueryError::MissingSyntax(document.source_id))?;

    let mut identifiers = document
        .compilation
        .identifier_meanings(document.source_id, range, cancellation, QueryPriority::Interactive)?
        .into_iter();

    let declarations = document.compilation.declaration_table();
    let mut lines = LineIndexes::default();
    let mut absolute = Vec::new();

    for token in syntax.source_unit().tokens() {
        if cancellation.is_cancelled() {
            return Err(QueryError::Cancelled);
        }

        if !token.full_range().overlaps(range) {
            continue;
        }

        for trivia in token
            .leading_trivia()
            .iter()
            .chain(token.trailing_trivia())
            .filter(|trivia| is_comment(trivia.kind()) && trivia.range().overlaps(range))
        {
            if let Some(range) = lines.range(source, trivia.range()) {
                push_semantic_token(&mut absolute, source, trivia.range(), range, 15, multiline_support);
            }
        }

        if token.is_missing() || !token.range().overlaps(range) {
            continue;
        }

        let token_type = if token.kind() == SyntaxKind::IdentifierToken {
            let (position, meaning) = identifiers
                .next()
                .expect("the compiler answers for every identifier in the range");

            assert_eq!(position, token.range().start(), "identifier meanings follow the source order");

            Some(identifier_token_type(meaning, declarations))
        } else {
            syntax_token_type(token.kind())
        };

        if let Some(token_type) = token_type
            && let Some(range) = lines.range(source, token.range())
        {
            push_semantic_token(&mut absolute, source, token.range(), range, token_type, multiline_support);
        }
    }

    absolute.sort_unstable();
    absolute.dedup();

    Ok(encode_semantic_tokens(absolute))
}

/// Returns the edit that turns the encoded tokens `old` into `new`, or `None` when they are equal.
///
/// Everything between the first and the last difference is replaced, which is small for an edit in one place.
fn token_edit(old: &[u32], new: &[u32]) -> Option<SemanticTokensEdit> {
    let prefix = old.iter().zip(new).take_while(|(old, new)| old == new).count();

    if prefix == old.len() && prefix == new.len() {
        return None;
    }

    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(old, new)| old == new)
        .count();

    Some(SemanticTokensEdit {
        start: prefix,
        delete_count: old.len() - prefix - suffix,
        data: new[prefix..new.len() - suffix].to_vec(),
    })
}

fn encode_semantic_tokens(tokens: Vec<(u32, u32, u32, u32)>) -> Vec<u32> {
    let mut data = Vec::with_capacity(tokens.len() * 5);
    let mut previous_line = 0;
    let mut previous_character = 0;

    for (line, character, length, token_type) in tokens {
        let delta_line = line - previous_line;

        let delta_character = if delta_line == 0 {
            character - previous_character
        } else {
            character
        };

        data.extend([delta_line, delta_character, length, token_type, 0]);

        previous_line = line;
        previous_character = character;
    }

    data
}

fn identifier_token_type(meaning: IdentifierMeaning, declarations: &DeclarationTable) -> u32 {
    let declaration = match meaning {
        IdentifierMeaning::Symbol(symbol) => return symbol_token_type(symbol.symbol_kind()),
        IdentifierMeaning::Declaration(declaration) => declarations.declaration(declaration),
        IdentifierMeaning::Unknown => None,
    };

    declaration.map_or(8, |declaration| declaration_token_type(declaration.kind()))
}

const fn syntax_token_type(kind: SyntaxKind) -> Option<u32> {
    if kind.is_keyword() {
        return Some(13);
    }

    match kind {
        SyntaxKind::StringLiteralToken | SyntaxKind::ByteStringLiteralToken | SyntaxKind::CharacterLiteralToken => {
            Some(16)
        }
        SyntaxKind::DecimalIntegerLiteralToken
        | SyntaxKind::BinaryIntegerLiteralToken
        | SyntaxKind::HexadecimalIntegerLiteralToken
        | SyntaxKind::RealLiteralToken
        | SyntaxKind::ImaginaryLiteralToken
        | SyntaxKind::TupleElementIndexToken => Some(17),
        _ if kind.is_expression_operator() => Some(18),
        _ => None,
    }
}

const fn symbol_token_type(kind: SymbolKind) -> u32 {
    match kind {
        SymbolKind::Module => 0,
        SymbolKind::Struct => 5,
        SymbolKind::Union => 3,
        SymbolKind::Trait => 4,
        SymbolKind::GenericTypeParameter => 6,
        SymbolKind::CallableParameter
        | SymbolKind::PredicateParameter
        | SymbolKind::ReceiverParameter
        | SymbolKind::AnonymousCallableParameter => 7,
        SymbolKind::StructField
        | SymbolKind::UnionPayloadField
        | SymbolKind::InherentTypeMember
        | SymbolKind::TraitTypeMember
        | SymbolKind::TraitTypeFulfillment => 9,
        SymbolKind::UnionVariant => 10,
        SymbolKind::Function
        | SymbolKind::Predicate
        | SymbolKind::CallableContract
        | SymbolKind::CallableOverload
        | SymbolKind::AnonymousCallable => 11,
        SymbolKind::TypeCallableMember
        | SymbolKind::Constructor
        | SymbolKind::Finalizer
        | SymbolKind::Destructor
        | SymbolKind::ScopeEnter
        | SymbolKind::ScopeExit
        | SymbolKind::TraitCallableMember
        | SymbolKind::TraitCallableFulfillment
        | SymbolKind::TraitPredicateMember
        | SymbolKind::TraitPredicateFulfillment
        | SymbolKind::TraitFinalizerRequirement
        | SymbolKind::TraitDestructorRequirement
        | SymbolKind::TraitScopeEnterRequirement
        | SymbolKind::TraitScopeExitRequirement
        | SymbolKind::TraitScopeEnterFulfillment
        | SymbolKind::TraitScopeExitFulfillment => 12,
        _ => 8,
    }
}

const fn declaration_token_type(kind: DeclarationKind) -> u32 {
    match kind {
        DeclarationKind::Module => 0,
        DeclarationKind::Struct => 5,
        DeclarationKind::Union => 3,
        DeclarationKind::Trait => 4,
        DeclarationKind::GenericTypeParameter => 6,
        DeclarationKind::CallableParameter | DeclarationKind::PredicateParameter => 7,
        DeclarationKind::StructField
        | DeclarationKind::UnionPayloadField
        | DeclarationKind::TraitTypeMember
        | DeclarationKind::ImplementationTypeMemberBinding => 9,
        DeclarationKind::UnionVariant => 10,
        DeclarationKind::Function
        | DeclarationKind::Predicate
        | DeclarationKind::CallableContract
        | DeclarationKind::CallableOverload => 11,
        DeclarationKind::TypeCallableMember
        | DeclarationKind::TypeConstructorMember
        | DeclarationKind::FinalizerMember
        | DeclarationKind::DestructorMember
        | DeclarationKind::ScopeEnterMember
        | DeclarationKind::ScopeExitMember
        | DeclarationKind::TraitCallableMember
        | DeclarationKind::TraitPredicateMember
        | DeclarationKind::TraitFinalizerRequirement
        | DeclarationKind::TraitDestructorRequirement
        | DeclarationKind::TraitScopeEnterRequirement
        | DeclarationKind::TraitScopeExitRequirement => 12,
        _ => 8,
    }
}

fn push_semantic_token(
    tokens: &mut Vec<(u32, u32, u32, u32)>,
    source: &SourceSnapshot,
    text_range: TextRange,
    range: Range,
    token_type: u32,
    multiline_support: bool,
) {
    if range.start.line == range.end.line {
        tokens.push((
            range.start.line,
            range.start.character,
            range.end.character.saturating_sub(range.start.character),
            token_type,
        ));

        return;
    }

    let Some(text) = source.text_slice(text_range) else {
        return;
    };

    if multiline_support {
        tokens.push((
            range.start.line,
            range.start.character,
            u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX),
            token_type,
        ));

        return;
    }

    for (line_offset, segment) in text.split('\n').enumerate() {
        let segment = segment.strip_suffix('\r').unwrap_or(segment);
        let length = u32::try_from(segment.encode_utf16().count()).unwrap_or(u32::MAX);

        if length == 0 {
            continue;
        }

        tokens.push((
            range.start.line.saturating_add(u32::try_from(line_offset).unwrap_or(u32::MAX)),
            if line_offset == 0 {
                range.start.character
            } else {
                0
            },
            length,
            token_type,
        ));
    }
}

const fn is_comment(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::LineCommentTrivia
            | SyntaxKind::BlockCommentTrivia
            | SyntaxKind::DocumentationLineCommentTrivia
            | SyntaxKind::DocumentationBlockCommentTrivia
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_compilation::CancellationToken;

    use super::{semantic_token_changes, semantic_tokens, semantic_tokens_in_range, token_edit};
    use crate::model::{Position, Range, SemanticTokenChanges};
    use crate::query::requests::QueryError;
    use crate::test_support::{document, feature_document};
    use crate::workspace::DocumentSnapshot;

    #[test]
    fn semantic_tokens_cover_keywords_and_comments() {
        let document = feature_document();
        let cancellation = CancellationToken::new();

        let tokens = semantic_tokens(&document, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        assert!(!tokens.data.is_empty());
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 7));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 8));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 11));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 13));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 15));
    }

    #[test]
    fn multiline_tokens_are_split_when_the_client_does_not_support_them() {
        let document = document(concat!("module app;\n", "/* first\n", "   second */\n",));

        let cancellation = CancellationToken::new();

        let tokens = semantic_tokens(&document, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        let comment_lines = absolute_tokens(&tokens.data)
            .into_iter()
            .filter(|token| token.3 == 15)
            .map(|token| token.0)
            .collect::<Vec<_>>();

        assert_eq!(comment_lines, [1, 2]);
    }

    #[test]
    fn cancelled_queries_stop_before_publishing_results() {
        let document = document("module app;\n");
        let cancellation = CancellationToken::new();

        cancellation.cancel();

        assert!(matches!(
            semantic_tokens(&document, &cancellation, false),
            Err(QueryError::Cancelled)
        ));
    }

    #[test]
    fn a_token_edit_replaces_only_what_differs() {
        for (old, new) in [
            (vec![1, 2, 3, 4], vec![1, 9, 9, 3, 4]),
            (vec![1, 1, 1], vec![1, 1]),
            (vec![1, 1], vec![1, 1, 1]),
            (vec![], vec![5]),
            (vec![5], vec![]),
            (vec![1, 2], vec![3, 4]),
        ] {
            let edit = token_edit(&old, &new).unwrap_or_else(|| panic!("{old:?} and {new:?} differ"));
            let mut edited = old.clone();

            edited.splice(edit.start..edit.start + edit.delete_count, edit.data);

            assert_eq!(edited, new, "{old:?}");
        }
    }

    #[test]
    fn equal_tokens_need_no_edit() {
        assert_eq!(token_edit(&[1, 2, 3], &[1, 2, 3]), None);
    }

    #[test]
    fn a_repeated_request_reuses_the_tokens_of_the_version() {
        let document = document("module app;\n");
        let cancellation = CancellationToken::new();

        let kept = || {
            semantic_tokens(&document, &cancellation, false)
                .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

            document
                .tokens
                .last()
                .unwrap_or_else(|| panic!("the document should keep its tokens"))
        };

        assert!(Arc::ptr_eq(&kept(), &kept()));
    }

    #[test]
    fn token_changes_turn_the_previous_tokens_into_the_current_ones() {
        let cancellation = CancellationToken::new();
        let previous = document("module app;\n\nfunc first() {}\n\nfunc last() {}\n");

        let tokens = semantic_tokens(&previous, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        let current = next_version(&previous, "module app;\n\nfunc first(pos a: i32) {}\n\nfunc last() {}\n");
        let result_id = tokens.result_id.unwrap_or_else(|| panic!("all tokens should have a name"));

        let changes = semantic_token_changes(&current, &result_id, &cancellation, false)
            .unwrap_or_else(|error| panic!("token changes should complete: {error:?}"));

        let SemanticTokenChanges::Edits { edits, .. } = changes else {
            panic!("the document should still keep the previous tokens");
        };

        let mut edited = tokens.data;

        for edit in edits {
            edited.splice(edit.start..edit.start + edit.delete_count, edit.data);
        }

        let expected = semantic_tokens(&current, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        assert_eq!(edited, expected.data);
    }

    #[test]
    fn token_changes_since_an_unknown_answer_are_all_tokens() {
        let changes = semantic_token_changes(&document("module app;\n"), "unknown", &CancellationToken::new(), false)
            .unwrap_or_else(|error| panic!("token changes should complete: {error:?}"));

        assert!(matches!(changes, SemanticTokenChanges::All(tokens) if !tokens.data.is_empty()));
    }

    #[test]
    fn tokens_in_a_range_are_those_of_the_document_that_the_range_touches() {
        let document = feature_document();
        let cancellation = CancellationToken::new();

        let all = semantic_tokens(&document, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        let range = Range {
            start: Position { line: 4, character: 0 },
            end: Position { line: 10, character: 0 },
        };

        let in_range = semantic_tokens_in_range(&document, range, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        let expected = absolute_tokens(&all.data)
            .into_iter()
            .filter(|token| (4..10).contains(&token.0))
            .collect::<Vec<_>>();

        assert_eq!(absolute_tokens(&in_range.data), expected);
    }

    /// Opens `text` as the version of the document that follows `previous`.
    fn next_version(previous: &DocumentSnapshot, text: &str) -> DocumentSnapshot {
        let mut next = document(text);

        next.tokens = Arc::clone(&previous.tokens);
        next.compilation_revision.generation = previous.compilation_revision.generation + 1;

        next
    }

    fn absolute_tokens(data: &[u32]) -> Vec<(u32, u32, u32, u32)> {
        let mut line = 0_u32;
        let mut character = 0_u32;
        let mut tokens = Vec::new();

        for token in data.as_chunks::<5>().0 {
            line = line.saturating_add(token[0]);

            character = if token[0] == 0 {
                character.saturating_add(token[1])
            } else {
                token[1]
            };

            tokens.push((line, character, token[2], token[3]));
        }

        tokens
    }
}
