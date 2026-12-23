use bray_compilation::{CancellationToken, IdentifierMeaning, QueryPriority};
use bray_declarations::{DeclarationKind, DeclarationTable};
use bray_source::{SourceSnapshot, TextRange};
use bray_symbols::SymbolKind;
use bray_syntax::SyntaxKind;

use crate::model::{Range, SemanticTokens};
use crate::workspace::DocumentSnapshot;

use super::requests::{LineIndexes, QueryError, source};

pub(super) fn semantic_tokens(
    document: &DocumentSnapshot,
    cancellation: &CancellationToken,
    multiline_support: bool,
) -> Result<SemanticTokens, QueryError> {
    let source = source(document)?;

    let syntax = document
        .compilation
        .source_unit_syntax(document.source_id)
        .ok_or(QueryError::MissingSyntax(document.source_id))?;

    let mut identifiers = document
        .compilation
        .identifier_meanings(document.source_id, cancellation, QueryPriority::Interactive)?
        .into_iter();

    let declarations = document.compilation.declaration_table();
    let mut lines = LineIndexes::default();
    let mut absolute = Vec::new();

    for token in syntax.source_unit().tokens() {
        if cancellation.is_cancelled() {
            return Err(QueryError::Cancelled);
        }

        for trivia in token
            .leading_trivia()
            .iter()
            .chain(token.trailing_trivia())
            .filter(|trivia| is_comment(trivia.kind()))
        {
            if let Some(range) = lines.range(source, trivia.range()) {
                push_semantic_token(&mut absolute, source, trivia.range(), range, 15, multiline_support);
            }
        }

        if token.is_missing() || token.range().is_empty() {
            continue;
        }

        let token_type = if token.kind() == SyntaxKind::IdentifierToken {
            let (position, meaning) = identifiers
                .next()
                .expect("the compiler answers for every identifier in the source");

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

    Ok(SemanticTokens { data: encode_semantic_tokens(absolute) })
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
    use bray_compilation::CancellationToken;

    use super::semantic_tokens;
    use crate::query::requests::QueryError;
    use crate::test_support::{document, feature_document};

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
