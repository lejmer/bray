use std::sync::Arc;

use bray_diagnostics::{Diagnostic, DiagnosticBag};
use bray_source::{SourceSnapshot, TextSize};
use bray_syntax::SyntaxToken;

use super::scanner::{LexerScanMode, scan_token_at};
use super::stream::lex_source_unit;

/// A position in the tokens of one source.
///
/// Creating it reads the whole source once. A clone shares the tokens, so trying out a way to read them is cheap.
/// Whitespace and comments are preserved as token trivia.
#[derive(Clone, Debug)]
pub struct LexerTokenSource {
    snapshot: SourceSnapshot,
    /// All tokens of the source. The last one is the end of the source.
    tokens: Arc<Vec<SyntaxToken>>,
    /// The first of `tokens` that starts at the position or after it.
    next: usize,
    /// The tokens from the position up to `next`, the last one first. The position is inside one of `tokens` only after
    /// the parser took a part of it.
    rescanned: Vec<SyntaxToken>,
    diagnostics: DiagnosticBag,
}

impl LexerTokenSource {
    /// Reads the tokens of a source and starts at the first one.
    pub fn new(snapshot: SourceSnapshot) -> Self {
        let (tokens, diagnostics) = lex_source_unit(&snapshot).into_parts();

        Self {
            snapshot,
            tokens: Arc::new(tokens),
            next: 0,
            rescanned: Vec::new(),
            diagnostics,
        }
    }

    /// Returns the source snapshot being lexed.
    pub const fn source(&self) -> &SourceSnapshot {
        &self.snapshot
    }

    /// Returns the current position as a UTF-8 byte offset.
    pub fn current_offset(&self) -> TextSize {
        self.peek().full_range().start()
    }

    /// Returns the lexical diagnostics of the source.
    pub const fn diagnostics(&self) -> &DiagnosticBag {
        &self.diagnostics
    }

    /// Consumes the token source and returns its lexical diagnostics.
    pub fn into_diagnostics(self) -> DiagnosticBag {
        self.diagnostics
    }

    /// Returns the next token without consuming it.
    pub fn peek(&self) -> &SyntaxToken {
        self.lookahead(0)
    }

    /// Returns the token `distance` positions after the current one.
    ///
    /// `distance == 0` is the same token returned by [`peek`](Self::peek).
    /// Lookahead past the end of the source returns the end-of-file token.
    pub fn lookahead(&self, distance: usize) -> &SyntaxToken {
        match distance.checked_sub(self.rescanned.len()) {
            None => &self.rescanned[self.rescanned.len() - 1 - distance],
            Some(distance) => &self.tokens[(self.next + distance).min(self.tokens.len() - 1)],
        }
    }

    /// Consumes and returns the next token.
    ///
    /// Consuming EOF is idempotent: the position remains at the source end and
    /// later consumes return EOF again.
    pub fn consume(&mut self) -> SyntaxToken {
        // A token shares its immutable trivia with its clones.
        let token = self.peek().clone();

        if token.is_end_of_file() {
            self.move_to(token.full_range().end());
        } else if self.rescanned.pop().is_none() {
            self.next += 1;
        }

        token
    }

    /// Consumes the next token using the parser-selected tuple-index scan mode.
    ///
    /// This is used after a member-access dot, where the lexical grammar treats
    /// decimal digits as tuple element indices before ordinary numeric-literal
    /// scanning.
    pub fn consume_tuple_element_index_after_dot(&mut self) -> SyntaxToken {
        self.consume_with_mode(LexerScanMode::TupleElementIndexAfterDot)
    }

    pub(crate) fn consume_type_punctuation(&mut self) -> SyntaxToken {
        self.consume_with_mode(LexerScanMode::TypePunctuation)
    }

    fn consume_with_mode(&mut self, mode: LexerScanMode) -> SyntaxToken {
        let token = self.scan_token_at(self.current_offset(), mode);

        self.move_to(token.full_range().end());

        token
    }

    pub(crate) fn at_generic_close(&self) -> bool {
        self.peek().text(self.snapshot.text()).is_some_and(|text| text.starts_with('>'))
    }

    /// Moves forward to an offset, which can lie inside a token that was read in another mode.
    fn move_to(&mut self, mut offset: TextSize) {
        self.rescanned.clear();

        loop {
            while !self.tokens[self.next].is_end_of_file() && self.tokens[self.next].full_range().end() <= offset {
                self.next += 1;
            }

            if self.tokens[self.next].full_range().start() == offset {
                break;
            }

            let token = self.scan_token_at(offset, LexerScanMode::Normal);
            let reached_end = token.is_end_of_file();

            offset = token.full_range().end();
            self.rescanned.push(token);

            if reached_end {
                break;
            }
        }

        self.rescanned.reverse();
    }

    /// Reads a part of a token. What is wrong with it joins the diagnostics where its text stands in the source.
    fn scan_token_at(&mut self, offset: TextSize, mode: LexerScanMode) -> SyntaxToken {
        let scan = scan_token_at(&self.snapshot, offset, mode);

        // A bag shares its diagnostics with its clones.
        let diagnostics = scan.diagnostics().clone();
        let token = scan.into_token();

        if !diagnostics.is_empty() {
            let end = token.full_range().end();

            let is_before = |diagnostic: &&Diagnostic| {
                diagnostic
                    .primary_span()
                    .is_some_and(|span| span.resolve(&self.snapshot).range().start() < end)
            };

            self.diagnostics = self
                .diagnostics
                .iter()
                .take_while(is_before)
                .chain(diagnostics.iter())
                .chain(self.diagnostics.iter().skip_while(is_before))
                .cloned()
                .collect();
        }

        token
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceVersion};
    use bray_testing::{assert_goal_state_diagnostics, diagnostics_of_kind};
    use std::ops::Deref;

    use super::LexerTokenSource;
    use crate::test_support::{diagnostic_kinds, token_kinds};
    use bray_source::{SourceSnapshot, TextRange, TextSize};
    use bray_syntax::{SyntaxKind, SyntaxToken, SyntaxTrivia};

    #[test]
    fn peek_does_not_consume_the_next_token() {
        let snapshot = snapshot("ab cd");

        let mut source = LexerTokenSource::new(snapshot);

        // The comparison below outlives the borrow of the source.
        let token = source.peek().clone();

        assert_eq!(token.kind(), SyntaxKind::IdentifierToken);
        assert_eq!(token_text(source.source().text(), &token), "ab");

        assert_eq!(token.range(), TextRange::new(TextSize::ZERO, TextSize::new(2)));

        assert_eq!(source.current_offset(), TextSize::ZERO);

        let consumed = source.consume();

        assert_eq!(consumed, token);
        assert_eq!(source.current_offset(), TextSize::new(3));
    }

    #[test]
    fn lookahead_is_zero_based_and_does_not_advance() {
        let source = LexerTokenSource::new(snapshot("a b c"));

        let texts = [0, 1, 2, 3].map(|distance| token_text(source.source().text(), source.lookahead(distance)));

        assert_eq!(texts, ["a", "b", "c", ""]);
        assert_eq!(source.lookahead(3).kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(source.current_offset(), TextSize::ZERO);
    }

    #[test]
    fn consume_advances_by_utf8_byte_ranges() {
        let snapshot = snapshot("é+");

        let mut source = LexerTokenSource::new(snapshot);

        let invalid = source.consume();
        let plus = source.consume();
        let eof = source.consume();

        assert_eq!(invalid.kind(), SyntaxKind::InvalidToken);
        assert_eq!(token_text(source.source().text(), &invalid), "é");

        assert_eq!(invalid.range(), TextRange::new(TextSize::ZERO, TextSize::new(2)));

        assert_eq!(plus.range(), TextRange::new(TextSize::new(2), TextSize::new(3)));

        assert_eq!(plus.kind(), SyntaxKind::PlusToken);
        assert_eq!(eof.kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(eof.range(), TextRange::empty(TextSize::new(3)));
        assert_eq!(source.current_offset(), TextSize::new(3));
    }

    #[test]
    fn eof_is_stable_when_peeked_or_consumed_repeatedly() {
        let snapshot = snapshot("");

        let mut source = LexerTokenSource::new(snapshot);

        let peeked = source.peek().clone();
        let consumed = source.consume();
        let consumed_again = source.consume();

        assert_eq!(peeked.kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(consumed.kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(consumed_again.kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(peeked.range(), TextRange::empty(TextSize::ZERO));
        assert_eq!(consumed.range(), peeked.range());
        assert_eq!(consumed_again.range(), peeked.range());
        assert_eq!(source.current_offset(), TextSize::ZERO);
    }

    #[test]
    fn eof_after_skipped_whitespace_advances_to_source_end_when_consumed() {
        let snapshot = snapshot(" \t\r\n");

        let mut source = LexerTokenSource::new(snapshot);

        let eof = source.consume();

        assert_eq!(eof.kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(eof.range(), TextRange::empty(TextSize::new(4)));

        assert_eq!(trivia_texts(source.source().text(), eof.leading_trivia()), [" \t\r\n"]);

        assert_eq!(source.current_offset(), TextSize::new(4));
    }

    #[test]
    fn lookahead_past_eof_returns_eof() {
        let snapshot = snapshot("a");

        let source = LexerTokenSource::new(snapshot);

        let token = source.lookahead(5);

        assert_eq!(token.kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(token.range(), TextRange::empty(TextSize::new(1)));
        assert_eq!(source.current_offset(), TextSize::ZERO);
    }

    #[test]
    fn tuple_index_scan_after_dot_has_a_parser_driven_entrypoint() {
        let snapshot = snapshot(".1");

        let mut source = LexerTokenSource::new(snapshot);

        let dot = source.consume();
        let cached_ordinary_next = source.lookahead(0).clone();
        let tuple_index = source.consume_tuple_element_index_after_dot();

        assert_eq!(token_text(source.source().text(), &dot), ".");
        assert_eq!(dot.kind(), SyntaxKind::DotToken);

        assert_eq!(token_text(source.source().text(), &cached_ordinary_next), "1");

        assert_eq!(cached_ordinary_next.kind(), SyntaxKind::DecimalIntegerLiteralToken);

        assert_eq!(tuple_index.kind(), SyntaxKind::TupleElementIndexToken);
        assert_eq!(token_text(source.source().text(), &tuple_index), "1");

        assert_eq!(tuple_index.range(), TextRange::new(TextSize::new(1), TextSize::new(2)));

        assert_eq!(source.current_offset(), TextSize::new(2));
    }

    #[test]
    fn keywords_win_only_after_scanning_the_full_identifier_text() {
        let tokens = token_stream("if ifx self Self bool");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::IfKeyword,
                SyntaxKind::IdentifierToken,
                SyntaxKind::SelfValueKeyword,
                SyntaxKind::SelfTypeKeyword,
                SyntaxKind::IdentifierToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), ["if", "ifx", "self", "Self", "bool", ""]);
    }

    #[test]
    fn ascii_identifiers_can_contain_digits_and_underscores_after_the_first_character() {
        let tokens = token_stream("parse_int BufferReader value2");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::IdentifierToken,
                SyntaxKind::IdentifierToken,
                SyntaxKind::IdentifierToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), ["parse_int", "BufferReader", "value2", ""]);
    }

    #[test]
    fn underscore_is_a_single_token_unless_adjacent_identifier_text_makes_it_invalid() {
        let tokens = token_stream("_ _foo __ _1");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::UnderscoreToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), ["_", "_foo", "__", "_1", ""]);
    }

    #[test]
    fn operator_and_punctuation_tokens_use_longest_matching() {
        let tokens = token_stream(
            "-> == != <= >= && || << >> ** += -= *= /= %= @= &= |= ^= <<= >>= **= .. .* ( ) { } [ ] , ; : . ? = + - * / % @ & | ^ ~ ! < > _",
        );

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::ArrowToken,
                SyntaxKind::EqualsEqualsToken,
                SyntaxKind::BangEqualsToken,
                SyntaxKind::LessEqualsToken,
                SyntaxKind::GreaterEqualsToken,
                SyntaxKind::AmpersandAmpersandToken,
                SyntaxKind::PipePipeToken,
                SyntaxKind::LessLessToken,
                SyntaxKind::GreaterGreaterToken,
                SyntaxKind::StarStarToken,
                SyntaxKind::PlusEqualsToken,
                SyntaxKind::MinusEqualsToken,
                SyntaxKind::StarEqualsToken,
                SyntaxKind::SlashEqualsToken,
                SyntaxKind::PercentEqualsToken,
                SyntaxKind::AtEqualsToken,
                SyntaxKind::AmpersandEqualsToken,
                SyntaxKind::PipeEqualsToken,
                SyntaxKind::CaretEqualsToken,
                SyntaxKind::LessLessEqualsToken,
                SyntaxKind::GreaterGreaterEqualsToken,
                SyntaxKind::StarStarEqualsToken,
                SyntaxKind::DotDotToken,
                SyntaxKind::DotStarToken,
                SyntaxKind::OpenParenToken,
                SyntaxKind::CloseParenToken,
                SyntaxKind::OpenBraceToken,
                SyntaxKind::CloseBraceToken,
                SyntaxKind::OpenBracketToken,
                SyntaxKind::CloseBracketToken,
                SyntaxKind::CommaToken,
                SyntaxKind::SemicolonToken,
                SyntaxKind::ColonToken,
                SyntaxKind::DotToken,
                SyntaxKind::QuestionToken,
                SyntaxKind::EqualsToken,
                SyntaxKind::PlusToken,
                SyntaxKind::MinusToken,
                SyntaxKind::StarToken,
                SyntaxKind::SlashToken,
                SyntaxKind::PercentToken,
                SyntaxKind::AtToken,
                SyntaxKind::AmpersandToken,
                SyntaxKind::PipeToken,
                SyntaxKind::CaretToken,
                SyntaxKind::TildeToken,
                SyntaxKind::BangToken,
                SyntaxKind::LessToken,
                SyntaxKind::GreaterToken,
                SyntaxKind::UnderscoreToken,
                SyntaxKind::EndOfFileToken,
            ]
        );
    }

    #[test]
    fn target_selection_is_one_token_and_a_star_directly_after_it_is_an_error() {
        let tokens = token_stream("1.* x.* ** 2");

        assert_eq!(token_texts(&tokens), ["1", ".*", "x", ".*", "**", "2", ""]);

        let source = consumed_source("x.**2");

        assert_eq!(
            diagnostic_kinds(source.diagnostics()),
            [DiagnosticKind::LexicalStarAfterTargetSelection]
        );
    }

    #[test]
    fn generic_application_close_is_separate_from_member_access() {
        let tokens = token_stream("Argument<u32>.with_options Generic<T>: T");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::IdentifierToken,
                SyntaxKind::LessToken,
                SyntaxKind::IdentifierToken,
                SyntaxKind::GreaterToken,
                SyntaxKind::DotToken,
                SyntaxKind::IdentifierToken,
                SyntaxKind::IdentifierToken,
                SyntaxKind::LessToken,
                SyntaxKind::IdentifierToken,
                SyntaxKind::GreaterToken,
                SyntaxKind::ColonToken,
                SyntaxKind::IdentifierToken,
                SyntaxKind::EndOfFileToken,
            ]
        );
    }

    #[test]
    fn type_punctuation_runs_keep_longest_expression_tokens() {
        let mut source = LexerTokenSource::new(snapshot("&&&&&T >>>>>T &&+ <&T"));

        let expected = [
            SyntaxKind::AmpersandAmpersandToken,
            SyntaxKind::AmpersandAmpersandToken,
            SyntaxKind::AmpersandToken,
            SyntaxKind::IdentifierToken,
            SyntaxKind::GreaterGreaterToken,
            SyntaxKind::GreaterGreaterToken,
            SyntaxKind::GreaterToken,
            SyntaxKind::IdentifierToken,
            SyntaxKind::AmpersandAmpersandToken,
            SyntaxKind::PlusToken,
            SyntaxKind::LessToken,
            SyntaxKind::AmpersandToken,
            SyntaxKind::IdentifierToken,
        ];

        for kind in expected {
            assert_eq!(source.peek().kind(), kind);
            assert_eq!(source.consume().kind(), kind);
        }

        assert!(source.diagnostics().is_empty());
    }

    #[test]
    fn generic_close_scan_splits_adjacent_closing_angles() {
        let mut source = LexerTokenSource::new(snapshot(">>"));

        assert_eq!(source.peek().kind(), SyntaxKind::GreaterGreaterToken);

        assert_eq!(source.consume_type_punctuation().kind(), SyntaxKind::GreaterToken);

        assert_eq!(source.peek().kind(), SyntaxKind::GreaterToken);
    }

    #[test]
    fn generic_close_probe_keeps_the_position() {
        for (text, expected) in [
            (" /* c */ >==", true),
            ("\r>", false),
            ("&&T", false),
            ("/*", false),
        ] {
            let mut source = LexerTokenSource::new(snapshot(text));
            let offset = source.current_offset();

            assert_eq!(source.at_generic_close(), expected, "{text}");
            assert_eq!(source.current_offset(), offset);

            if expected {
                assert_eq!(source.consume_type_punctuation().kind(), SyntaxKind::GreaterToken);
            }
        }
    }

    #[test]
    fn a_part_of_a_token_is_read_again_until_the_tokens_of_the_source_continue() {
        let mut source = LexerTokenSource::new(snapshot("x.1.2.3 >>= y"));

        source.consume();
        source.consume();

        assert_eq!(source.consume_tuple_element_index_after_dot().range().start(), TextSize::new(2));

        let rest = [0, 1, 2].map(|distance| token_text(source.source().text(), source.lookahead(distance)));

        assert_eq!(rest, [".", "2.3", ">>="]);

        let mut fork = source.clone();

        fork.consume();
        fork.consume();

        assert_eq!(fork.consume_type_punctuation().kind(), SyntaxKind::GreaterToken);
        assert_eq!(fork.peek().kind(), SyntaxKind::GreaterEqualsToken);
        assert_eq!(token_text(fork.source().text(), fork.lookahead(1)), "y");
        assert_eq!(token_text(source.source().text(), source.peek()), ".");
    }

    #[test]
    fn adjacent_operators_split_into_the_longest_tokens() {
        let tokens = token_stream("=== ->> +- :: ...");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::EqualsEqualsToken,
                SyntaxKind::EqualsToken,
                SyntaxKind::ArrowToken,
                SyntaxKind::GreaterToken,
                SyntaxKind::PlusToken,
                SyntaxKind::MinusToken,
                SyntaxKind::ColonToken,
                SyntaxKind::ColonToken,
                SyntaxKind::EllipsisToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), ["==", "=", "->", ">", "+", "-", ":", ":", "...", ""]);
    }

    #[test]
    fn non_ascii_identifier_characters_make_identifier_like_text_invalid() {
        let tokens = token_stream("é aé");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), ["é", "aé", ""]);

        assert_eq!(tokens[1].range(), TextRange::new(TextSize::new(3), TextSize::new(6)));
    }

    #[test]
    fn numeric_literals_are_classified_by_spelling() {
        let tokens = token_stream("1 0b1010 0xFF 1.25 1e+10 1i 1.25i 0xFi");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::DecimalIntegerLiteralToken,
                SyntaxKind::BinaryIntegerLiteralToken,
                SyntaxKind::HexadecimalIntegerLiteralToken,
                SyntaxKind::RealLiteralToken,
                SyntaxKind::RealLiteralToken,
                SyntaxKind::ImaginaryLiteralToken,
                SyntaxKind::ImaginaryLiteralToken,
                SyntaxKind::ImaginaryLiteralToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(
            token_texts(&tokens),
            [
                "1", "0b1010", "0xFF", "1.25", "1e+10", "1i", "1.25i", "0xFi", ""
            ]
        );
    }

    #[test]
    fn numeric_literal_digit_separators_must_be_between_digits() {
        let tokens = token_stream("1_000 0b1010_0011 0xCAFE_BABE 1_ 1__2 0x_FF");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::DecimalIntegerLiteralToken,
                SyntaxKind::BinaryIntegerLiteralToken,
                SyntaxKind::HexadecimalIntegerLiteralToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(
            token_texts(&tokens),
            [
                "1_000",
                "0b1010_0011",
                "0xCAFE_BABE",
                "1_",
                "1__2",
                "0x_FF",
                ""
            ]
        );
    }

    #[test]
    fn malformed_numeric_literals_and_suffixes_are_invalid_single_tokens() {
        let tokens = token_stream("1i32 1u8 1.0r64 0b102 0x 1e+");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), ["1i32", "1u8", "1.0r64", "0b102", "0x", "1e+", ""]);
    }

    #[test]
    fn dot_prefixed_and_dot_suffixed_numbers_do_not_form_real_literals() {
        let tokens = token_stream(".5 1.");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::DotToken,
                SyntaxKind::DecimalIntegerLiteralToken,
                SyntaxKind::DecimalIntegerLiteralToken,
                SyntaxKind::DotToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), [".", "5", "1", ".", ""]);
    }

    #[test]
    fn character_and_string_literals_accept_valid_escapes() {
        let tokens = token_stream(r#"'a' '\'' '\n' '\u{1F600}' "text\n\u{41}""#);

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::CharacterLiteralToken,
                SyntaxKind::CharacterLiteralToken,
                SyntaxKind::CharacterLiteralToken,
                SyntaxKind::CharacterLiteralToken,
                SyntaxKind::StringLiteralToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(
            token_texts(&tokens),
            [
                r#"'a'"#,
                r#"'\''"#,
                r#"'\n'"#,
                r#"'\u{1F600}'"#,
                r#""text\n\u{41}""#,
                ""
            ]
        );
    }

    #[test]
    fn invalid_character_and_string_literal_spellings_are_single_tokens() {
        let tokens = token_stream(r#"'' 'ab' '\q' '\u{110000}' "bad\q" "\u{}""#);

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(
            token_texts(&tokens),
            [
                r#"''"#,
                r#"'ab'"#,
                r#"'\q'"#,
                r#"'\u{110000}'"#,
                r#""bad\q""#,
                r#""\u{}""#,
                ""
            ]
        );
    }

    #[test]
    fn unterminated_quoted_literals_stop_before_line_break_or_eof() {
        let tokens = token_stream("'a\n\"text");

        assert_eq!(
            token_kinds(&*tokens),
            [
                SyntaxKind::InvalidToken,
                SyntaxKind::InvalidToken,
                SyntaxKind::EndOfFileToken,
            ]
        );

        assert_eq!(token_texts(&tokens), ["'a", "\"text", ""]);
    }

    #[test]
    fn invalid_lexical_forms_emit_structured_diagnostics_and_recover() {
        let source = consumed_source("a \u{feff} \r é _foo $ z");

        assert_goal_state_diagnostics(source.diagnostics());

        let misplaced_bom = diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalMisplacedBom);

        bray_testing::assert_goal_state_diagnostic_kind(&misplaced_bom, DiagnosticKind::LexicalMisplacedBom);

        let lone_carriage_return = diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalLoneCarriageReturn);

        bray_testing::assert_goal_state_diagnostic_kind(
            &lone_carriage_return,
            DiagnosticKind::LexicalLoneCarriageReturn,
        );

        let non_ascii_identifier = diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalNonAsciiIdentifier);

        bray_testing::assert_goal_state_diagnostic_kind(
            &non_ascii_identifier,
            DiagnosticKind::LexicalNonAsciiIdentifier,
        );

        let invalid_identifier = diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalInvalidIdentifier);

        bray_testing::assert_goal_state_diagnostic_kind(&invalid_identifier, DiagnosticKind::LexicalInvalidIdentifier);

        let invalid_character = diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalInvalidCharacter);

        bray_testing::assert_goal_state_diagnostic_kind(&invalid_character, DiagnosticKind::LexicalInvalidCharacter);

        assert_eq!(
            diagnostic_kinds(source.diagnostics()),
            [
                DiagnosticKind::LexicalMisplacedBom,
                DiagnosticKind::LexicalLoneCarriageReturn,
                DiagnosticKind::LexicalNonAsciiIdentifier,
                DiagnosticKind::LexicalInvalidIdentifier,
                DiagnosticKind::LexicalInvalidCharacter,
            ]
        );

        assert_eq!(source.diagnostics().len(), 5);
    }

    #[test]
    fn malformed_literals_emit_specific_structured_diagnostics() {
        let source = consumed_source(r#"1u8 0x "bad\q" "\u{}" '' 'ab' '\u{110000}'"#);

        assert_goal_state_diagnostics(source.diagnostics());

        let invalid_suffix = diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalInvalidNumericSuffix);

        bray_testing::assert_goal_state_diagnostic_kind(&invalid_suffix, DiagnosticKind::LexicalInvalidNumericSuffix);

        let malformed_numeric =
            diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalMalformedNumericLiteral);

        bray_testing::assert_goal_state_diagnostic_kind(
            &malformed_numeric,
            DiagnosticKind::LexicalMalformedNumericLiteral,
        );

        let unknown_escape = diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalUnknownEscape);

        bray_testing::assert_goal_state_diagnostic_kind(&unknown_escape, DiagnosticKind::LexicalUnknownEscape);

        let invalid_unicode_escape =
            diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalInvalidUnicodeEscape);

        bray_testing::assert_goal_state_diagnostic_kind(
            &invalid_unicode_escape,
            DiagnosticKind::LexicalInvalidUnicodeEscape,
        );

        let malformed_character =
            diagnostics_of_kind(source.diagnostics(), DiagnosticKind::LexicalMalformedCharacterLiteral);

        bray_testing::assert_goal_state_diagnostic_kind(
            &malformed_character,
            DiagnosticKind::LexicalMalformedCharacterLiteral,
        );

        assert_eq!(
            diagnostic_kinds(source.diagnostics()),
            [
                DiagnosticKind::LexicalInvalidNumericSuffix,
                DiagnosticKind::LexicalMalformedNumericLiteral,
                DiagnosticKind::LexicalUnknownEscape,
                DiagnosticKind::LexicalInvalidUnicodeEscape,
                DiagnosticKind::LexicalMalformedCharacterLiteral,
                DiagnosticKind::LexicalMalformedCharacterLiteral,
                DiagnosticKind::LexicalInvalidUnicodeEscape,
            ]
        );
    }

    #[test]
    fn unterminated_literals_and_comments_emit_diagnostics_while_recovering_to_eof() {
        let string_source = consumed_source(r#""open"#);
        let character_source = consumed_source("'o");
        let comment_source = consumed_source("value /* open");

        assert_goal_state_diagnostics(string_source.diagnostics());
        assert_goal_state_diagnostics(character_source.diagnostics());
        assert_goal_state_diagnostics(comment_source.diagnostics());

        bray_testing::assert_goal_state_diagnostic_kind(
            string_source.diagnostics(),
            DiagnosticKind::LexicalUnterminatedStringLiteral,
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            character_source.diagnostics(),
            DiagnosticKind::LexicalUnterminatedCharacterLiteral,
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            comment_source.diagnostics(),
            DiagnosticKind::LexicalUnterminatedBlockComment,
        );

        assert_eq!(
            diagnostic_kinds(string_source.diagnostics()),
            [DiagnosticKind::LexicalUnterminatedStringLiteral]
        );

        assert_eq!(
            diagnostic_kinds(character_source.diagnostics()),
            [DiagnosticKind::LexicalUnterminatedCharacterLiteral]
        );

        assert_eq!(
            diagnostic_kinds(comment_source.diagnostics()),
            [DiagnosticKind::LexicalUnterminatedBlockComment]
        );

        assert_eq!(comment_source.diagnostics().len(), 1);
    }

    #[test]
    fn nested_unterminated_block_comment_edit_closes_every_remaining_comment() {
        let source = "value /* outer /* inner";
        let token_source = consumed_source(source);

        let diagnostic = token_source
            .diagnostics()
            .by_kind(DiagnosticKind::LexicalUnterminatedBlockComment)
            .next()
            .unwrap_or_else(|| panic!("nested comment must publish its termination diagnostic"));

        let [suggestion] = diagnostic.suggestions() else {
            panic!("nested comment must publish one complete correction: {diagnostic:?}");
        };

        let [edit] = suggestion.edits() else {
            panic!("nested comment correction must contain one edit: {suggestion:?}");
        };

        assert_eq!(edit.replacement(), "*/*/");

        let corrected = format!("{source}{}", edit.replacement());
        let reparsed = consumed_source(&corrected);

        assert!(reparsed.diagnostics().is_empty(), "{:#?}", reparsed.diagnostics());
    }

    #[test]
    fn diagnostics_of_a_part_of_a_token_keep_the_order_of_the_source() {
        let mut source = LexerTokenSource::new(snapshot("x.01 $"));

        source.consume();
        source.consume();
        source.consume_tuple_element_index_after_dot();

        assert_eq!(
            diagnostic_kinds(source.diagnostics()),
            [
                DiagnosticKind::LexicalMalformedNumericLiteral,
                DiagnosticKind::LexicalInvalidCharacter
            ]
        );
    }

    #[test]
    fn tuple_index_scan_rejects_leading_zeroes() {
        let snapshot = snapshot(".01");

        let mut source = LexerTokenSource::new(snapshot);

        assert_eq!(source.consume().kind(), SyntaxKind::DotToken);

        let token = source.consume_tuple_element_index_after_dot();

        assert_eq!(token.kind(), SyntaxKind::InvalidToken);
        assert_eq!(token_text(source.source().text(), &token), "01");
    }

    #[test]
    fn tokens_carry_leading_and_trailing_trivia_once() {
        let mut source = LexerTokenSource::new(snapshot("  func // hi\r\n  main"));

        let function_keyword = source.consume();
        let main_identifier = source.consume();

        assert_eq!(function_keyword.kind(), SyntaxKind::FuncKeyword);

        assert_eq!(token_text(source.source().text(), &function_keyword), "func");

        assert_eq!(function_keyword.range(), TextRange::new(TextSize::new(2), TextSize::new(6)));

        assert_eq!(trivia_kinds(function_keyword.leading_trivia()), [SyntaxKind::WhitespaceTrivia]);

        assert_eq!(trivia_texts(source.source().text(), function_keyword.leading_trivia()), ["  "]);

        assert_eq!(
            trivia_kinds(function_keyword.trailing_trivia()),
            [
                SyntaxKind::WhitespaceTrivia,
                SyntaxKind::LineCommentTrivia,
                SyntaxKind::WhitespaceTrivia,
            ]
        );

        assert_eq!(
            trivia_texts(source.source().text(), function_keyword.trailing_trivia()),
            [" ", "// hi", "\r\n"]
        );

        assert_eq!(main_identifier.kind(), SyntaxKind::IdentifierToken);
        assert_eq!(token_text(source.source().text(), &main_identifier), "main");

        assert_eq!(trivia_kinds(main_identifier.leading_trivia()), [SyntaxKind::WhitespaceTrivia]);

        assert_eq!(trivia_texts(source.source().text(), main_identifier.leading_trivia()), ["  "]);

        assert!(main_identifier.trailing_trivia().next().is_none());
    }

    #[test]
    fn eof_carries_final_trivia_after_the_last_ordinary_token() {
        let mut source = LexerTokenSource::new(snapshot("func\n// final\r\n"));

        let function_keyword = source.consume();
        let eof = source.consume();

        assert_eq!(function_keyword.kind(), SyntaxKind::FuncKeyword);

        assert_eq!(trivia_texts(source.source().text(), function_keyword.trailing_trivia()), ["\n"]);

        assert_eq!(eof.kind(), SyntaxKind::EndOfFileToken);
        assert_eq!(eof.range(), TextRange::empty(TextSize::new(15)));

        assert_eq!(
            trivia_kinds(eof.leading_trivia()),
            [SyntaxKind::LineCommentTrivia, SyntaxKind::WhitespaceTrivia,]
        );

        assert_eq!(trivia_texts(source.source().text(), eof.leading_trivia()), ["// final", "\r\n"]);

        assert!(eof.trailing_trivia().next().is_none());
    }

    #[test]
    fn documentation_and_nested_block_comments_are_preserved_as_trivia() {
        let tokens = token_stream("/// line\n/** block */\n/* outer /* inner */ end */\nvalue");

        let value = match tokens.first() {
            Some(token) => token,
            None => panic!("test source should produce a token"),
        };

        assert_eq!(value.kind(), SyntaxKind::IdentifierToken);

        assert_eq!(
            trivia_kinds(value.leading_trivia()),
            [
                SyntaxKind::DocumentationLineCommentTrivia,
                SyntaxKind::WhitespaceTrivia,
                SyntaxKind::DocumentationBlockCommentTrivia,
                SyntaxKind::WhitespaceTrivia,
                SyntaxKind::BlockCommentTrivia,
                SyntaxKind::WhitespaceTrivia,
            ]
        );

        assert_eq!(
            trivia_texts(tokens.source_text(), value.leading_trivia()),
            [
                "/// line",
                "\n",
                "/** block */",
                "\n",
                "/* outer /* inner */ end */",
                "\n",
            ]
        );
    }

    #[test]
    fn token_stream_reconstructs_source_text_with_trivia() {
        let text = "  func // hi\r\n/** docs */\nvalue /* tail */\n// eof\n";
        let tokens = token_stream(text);

        let reconstructed: String = tokens.iter().map(|token| token.full_text(tokens.source_text())).collect();

        assert_eq!(reconstructed, text);
    }

    #[test]
    fn lexer_token_sources_are_send_and_sync() {
        assert_send_sync::<LexerTokenSource>();
    }

    fn assert_send_sync<T: Send + Sync>() {}

    struct TokenStream {
        snapshot: SourceSnapshot,
        tokens: Vec<SyntaxToken>,
    }

    impl TokenStream {
        fn source_text(&self) -> &str {
            self.snapshot.text()
        }
    }

    impl Deref for TokenStream {
        type Target = [SyntaxToken];

        fn deref(&self) -> &Self::Target {
            &self.tokens
        }
    }

    fn token_stream(text: &str) -> TokenStream {
        let snapshot = snapshot(text);
        let mut source = LexerTokenSource::new(snapshot.clone());
        let mut tokens = Vec::new();

        loop {
            let token = source.consume();
            let is_eof = token.kind() == SyntaxKind::EndOfFileToken;

            tokens.push(token);

            if is_eof {
                return TokenStream { snapshot, tokens };
            }
        }
    }

    fn token_texts(tokens: &TokenStream) -> Vec<&str> {
        tokens.iter().map(|token| token_text(tokens.source_text(), token)).collect()
    }

    fn trivia_kinds(trivia: impl Iterator<Item = SyntaxTrivia>) -> Vec<SyntaxKind> {
        trivia.map(SyntaxTrivia::kind).collect()
    }

    fn trivia_texts(source_text: &str, trivia: impl Iterator<Item = SyntaxTrivia>) -> Vec<&str> {
        trivia
            .map(|trivia| match trivia.text(source_text) {
                Some(text) => text,
                None => panic!("test trivia range should resolve into source text"),
            })
            .collect()
    }

    fn token_text<'source>(source_text: &'source str, token: &SyntaxToken) -> &'source str {
        match token.text(source_text) {
            Some(text) => text,
            None => panic!("test token range should resolve into source text"),
        }
    }

    fn consumed_source(text: &str) -> LexerTokenSource {
        let mut source = LexerTokenSource::new(snapshot(text));

        loop {
            let token = source.consume();

            if token.kind() == SyntaxKind::EndOfFileToken {
                return source;
            }
        }
    }

    fn snapshot(text: &str) -> SourceSnapshot {
        match SourceSnapshot::new(
            SourceId::new(0),
            SourceIdentity::new(0),
            SourceOrigin::virtual_source("lexer-test"),
            SourceVersion::new(0),
            text,
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("test source should fit in TextSize: {error:?}"),
        }
    }
}
