use bray_diagnostics::DiagnosticBag;
use bray_source::{SourceSnapshot, TextRange, TextSize};
use bray_syntax::{SyntaxKind, SyntaxToken, is_identifier_continue, is_identifier_start};

use super::diagnostic;
use super::literal::{
    scan_character_literal, scan_numeric_literal, scan_string_literal, scan_tuple_element_index_token,
};
use super::text::{
    first_character, make_scalar_token, make_token, offset_after_character, text_size_from_usize, text_size_to_usize,
    token_text,
};
use super::trivia::{TriviaPosition, scan_trivia};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LexerScanMode {
    Normal,
    TypePunctuation,
    TupleElementIndexAfterDot,
}

/// Scans the token at `start` with its trivia and adds what is wrong with its text to `diagnostics`.
pub(super) fn scan_token_at(
    snapshot: &SourceSnapshot,
    start: TextSize,
    mode: LexerScanMode,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    if snapshot.text_len() < start {
        panic!("lexer cursor moved past source text");
    }

    let leading_trivia = scan_trivia(snapshot, start, TriviaPosition::Leading, diagnostics);
    let token_start = leading_trivia.last().map_or(start, |last| last.end());

    if token_start == snapshot.text_len() {
        return SyntaxToken::end_of_file(token_start).with_leading_trivia(leading_trivia);
    }

    let token = scan_token_core(snapshot, token_start, mode, diagnostics).with_leading_trivia(leading_trivia);
    let trailing_trivia = scan_trivia(snapshot, token.end(), TriviaPosition::Trailing, diagnostics);

    // The trivia that ends the source belongs to the end-of-file token.
    if trailing_trivia.last().is_some_and(|last| last.end() == snapshot.text_len()) {
        return token;
    }

    token.with_trailing_trivia(trailing_trivia)
}

fn scan_token_core(
    snapshot: &SourceSnapshot,
    start: TextSize,
    mode: LexerScanMode,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    match mode {
        LexerScanMode::Normal => scan_normal_token(snapshot, start, diagnostics),
        LexerScanMode::TypePunctuation => match first_character(snapshot, start) {
            Some('>') => make_scalar_token(SyntaxKind::GreaterToken, start, '>'),
            Some('&') => make_scalar_token(SyntaxKind::AmpersandToken, start, '&'),
            _ => scan_normal_token(snapshot, start, diagnostics),
        },
        LexerScanMode::TupleElementIndexAfterDot => scan_tuple_element_index_or_normal(snapshot, start, diagnostics),
    }
}

fn scan_normal_token(snapshot: &SourceSnapshot, start: TextSize, diagnostics: &mut DiagnosticBag) -> SyntaxToken {
    let character = match first_character(snapshot, start) {
        Some(character) => character,
        None => return SyntaxToken::end_of_file(start),
    };

    if is_identifier_start(character) {
        if character == 'b' && snapshot.bytes().get(text_size_to_usize(start) + 1) == Some(&b'"') {
            return scan_string_literal(snapshot, start, true, diagnostics);
        }

        return scan_identifier_or_keyword(snapshot, start, diagnostics);
    }

    if character == '_' {
        return scan_underscore_or_invalid_identifier(snapshot, start, diagnostics);
    }

    if character.is_ascii_digit() {
        return scan_numeric_literal(snapshot, start, diagnostics);
    }

    if character == '\'' {
        return scan_character_literal(snapshot, start, diagnostics);
    }

    if character == '"' {
        return scan_string_literal(snapshot, start, false, diagnostics);
    }

    if let Some(kind) = delimiter_or_separator_kind(character) {
        return make_scalar_token(kind, start, character);
    }

    if is_operator_cluster_character(character) {
        return scan_operator_or_punctuation_token(snapshot, start, diagnostics);
    }

    if is_non_ascii_identifier_character(character) {
        let end = invalid_identifier_like_end(snapshot, start);

        return scan_invalid_identifier_like_token(snapshot, start, end, diagnostics);
    }

    scan_invalid_scalar_token(snapshot, start, diagnostics)
}

fn scan_tuple_element_index_or_normal(
    snapshot: &SourceSnapshot,
    start: TextSize,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    let character = match first_character(snapshot, start) {
        Some(character) => character,
        None => return SyntaxToken::end_of_file(start),
    };

    if character.is_ascii_digit() {
        return scan_tuple_element_index_token(snapshot, start, diagnostics);
    }

    scan_normal_token(snapshot, start, diagnostics)
}

fn scan_identifier_or_keyword(
    snapshot: &SourceSnapshot,
    start: TextSize,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    match identifier_like_end(snapshot, start) {
        IdentifierScanEnd::Valid(end) => {
            let text = token_text(snapshot, TextRange::new(start, end));
            let kind = keyword_kind(text).unwrap_or(SyntaxKind::IdentifierToken);

            make_token(kind, start, end)
        }
        IdentifierScanEnd::Invalid(end) => scan_invalid_identifier_like_token(snapshot, start, end, diagnostics),
    }
}

fn scan_underscore_or_invalid_identifier(
    snapshot: &SourceSnapshot,
    start: TextSize,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    let end = offset_after_character(start, '_');

    match first_character(snapshot, end) {
        Some(character) if is_identifier_continue(character) || is_non_ascii_identifier_character(character) => {
            let end = invalid_identifier_like_end(snapshot, start);

            scan_invalid_identifier_like_token(snapshot, start, end, diagnostics)
        }
        _ => make_token(SyntaxKind::UnderscoreToken, start, end),
    }
}

/// Scans the longest operator or punctuation token at `start`, so a run like `<&` is `<` followed by `&`.
fn scan_operator_or_punctuation_token(
    snapshot: &SourceSnapshot,
    start: TextSize,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    let end = operator_cluster_end(snapshot, start);
    let run = token_text(snapshot, TextRange::new(start, end));

    // Each operator character is a token by itself, and all of them are ASCII.
    let (kind, length) = (1..=run.len())
        .rev()
        .find_map(|length| operator_or_punctuation_kind(&run[..length]).map(|kind| (kind, length)))
        .expect("an operator character is a token by itself");

    let end = text_size_from_usize(text_size_to_usize(start) + length);
    let token = make_token(kind, start, end);

    // `x.**2` would otherwise read as `x.* * 2`, so a `*` directly after `.*` is an error.
    if kind == SyntaxKind::DotStarToken && run[length..].starts_with('*') {
        let star = TextRange::new(end, text_size_from_usize(text_size_to_usize(end) + 1));

        diagnostics.add(diagnostic::star_after_target_selection(snapshot, star));
    }

    token
}

fn scan_invalid_identifier_like_token(
    snapshot: &SourceSnapshot,
    start: TextSize,
    end: TextSize,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    let range = TextRange::new(start, end);
    let token = make_token(SyntaxKind::InvalidToken, start, end);

    diagnostics.add(match first_non_ascii_identifier_character(snapshot, start, end) {
        Some(character) => diagnostic::non_ascii_identifier(snapshot, range, character),
        None => diagnostic::invalid_identifier(snapshot, range),
    });

    token
}

fn scan_invalid_scalar_token(
    snapshot: &SourceSnapshot,
    start: TextSize,
    diagnostics: &mut DiagnosticBag,
) -> SyntaxToken {
    let character = match first_character(snapshot, start) {
        Some(character) => character,
        None => return SyntaxToken::end_of_file(start),
    };

    let token = make_scalar_token(SyntaxKind::InvalidToken, start, character);
    let range = token.range();

    diagnostics.add(match character {
        '\u{feff}' => diagnostic::misplaced_bom(snapshot, range),
        '\r' => diagnostic::lone_carriage_return(snapshot, range),
        _ => diagnostic::invalid_character(snapshot, range, character),
    });

    token
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IdentifierScanEnd {
    Valid(TextSize),
    Invalid(TextSize),
}

fn identifier_like_end(snapshot: &SourceSnapshot, start: TextSize) -> IdentifierScanEnd {
    let bytes = snapshot.bytes();

    let mut index = text_size_to_usize(start);

    while let Some(byte) = bytes.get(index).copied() {
        if is_identifier_continue(char::from(byte)) {
            index += 1;
            continue;
        }

        break;
    }

    let end = text_size_from_usize(index);

    match first_character(snapshot, end) {
        Some(character) if is_non_ascii_identifier_character(character) => {
            IdentifierScanEnd::Invalid(invalid_identifier_like_end(snapshot, start))
        }
        _ => IdentifierScanEnd::Valid(end),
    }
}

fn invalid_identifier_like_end(snapshot: &SourceSnapshot, start: TextSize) -> TextSize {
    let mut end = start;

    while let Some(character) = first_character(snapshot, end) {
        if character.is_ascii() {
            if is_identifier_continue(character) {
                end = offset_after_character(end, character);
                continue;
            }

            break;
        }

        if is_non_ascii_identifier_character(character) {
            end = offset_after_character(end, character);
            continue;
        }

        break;
    }

    if end == start {
        match first_character(snapshot, start) {
            Some(character) => offset_after_character(start, character),
            None => start,
        }
    } else {
        end
    }
}

fn first_non_ascii_identifier_character(snapshot: &SourceSnapshot, start: TextSize, end: TextSize) -> Option<char> {
    let mut cursor = start;

    while cursor < end {
        let character = first_character(snapshot, cursor)?;

        if is_non_ascii_identifier_character(character) {
            return Some(character);
        }

        cursor = offset_after_character(cursor, character);
    }

    None
}

fn operator_cluster_end(snapshot: &SourceSnapshot, start: TextSize) -> TextSize {
    let bytes = snapshot.bytes();

    let mut index = text_size_to_usize(start);

    while let Some(byte) = bytes.get(index).copied() {
        let character = char::from(byte);

        if is_operator_cluster_character(character) {
            index += 1;
            continue;
        }

        break;
    }

    text_size_from_usize(index)
}

fn keyword_kind(text: &str) -> Option<SyntaxKind> {
    SyntaxKind::from_fixed_text(text).filter(|kind| kind.is_keyword())
}

fn operator_or_punctuation_kind(text: &str) -> Option<SyntaxKind> {
    SyntaxKind::from_fixed_text(text)
}

fn delimiter_or_separator_kind(character: char) -> Option<SyntaxKind> {
    SyntaxKind::from_fixed_character(character).filter(|kind| {
        matches!(
            kind,
            SyntaxKind::OpenParenToken
                | SyntaxKind::CloseParenToken
                | SyntaxKind::OpenBraceToken
                | SyntaxKind::CloseBraceToken
                | SyntaxKind::OpenBracketToken
                | SyntaxKind::CloseBracketToken
                | SyntaxKind::CommaToken
                | SyntaxKind::SemicolonToken
        )
    })
}

fn is_operator_cluster_character(character: char) -> bool {
    matches!(
        character,
        '-' | '=' | '!' | '<' | '>' | '&' | '|' | '*' | '.' | '+' | '/' | '%' | '@' | '^' | '~' | '?' | ':'
    )
}

fn is_non_ascii_identifier_character(character: char) -> bool {
    !character.is_ascii() && character.is_alphanumeric()
}
