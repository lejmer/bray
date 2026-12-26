use std::fmt::{self, Write};

use bray_source::{TextRange, TextSize};

use crate::green::{GreenToken, checked_add};
use crate::text::text_from_writer;
use crate::trivia::TriviaList;
use crate::{SyntaxKind, SyntaxTrivia};

/// Presence state for a syntax token.
///
/// Present tokens correspond to source text produced by lexing. Missing tokens
/// are parser-inserted recovery markers with an expected token kind and zero
/// source width.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SyntaxTokenPresence {
    /// Token text is present in source.
    Present,
    /// Token was inserted by syntax recovery.
    Missing,
}

impl SyntaxTokenPresence {
    /// Returns whether this token presence represents source text.
    pub const fn is_present(self) -> bool {
        matches!(self, Self::Present)
    }

    /// Returns whether this token presence represents parser recovery.
    pub const fn is_missing(self) -> bool {
        matches!(self, Self::Missing)
    }
}

/// Range-bearing syntax token produced by lexical analysis or syntax traversal.
///
/// A token stores its position plus leading and trailing trivia. Token text
/// is resolved from immutable source text by range, so tokens stay compact and
/// do not duplicate source spelling.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SyntaxToken {
    token: GreenToken,
    /// Where the leading trivia begins.
    start: TextSize,
}

impl SyntaxToken {
    /// Creates a token with no leading or trailing trivia.
    ///
    /// Panics when `kind` is not a token kind.
    pub fn new(kind: SyntaxKind, range: TextRange) -> Self {
        Self::with_trivia(kind, range, [], [])
    }

    /// Creates a token with explicit leading and trailing trivia.
    ///
    /// Panics when `kind` is not a token kind.
    pub fn with_trivia(
        kind: SyntaxKind,
        range: TextRange,
        leading_trivia: impl IntoIterator<Item = SyntaxTrivia>,
        trailing_trivia: impl IntoIterator<Item = SyntaxTrivia>,
    ) -> Self {
        Self::with_trivia_and_presence(kind, range, SyntaxTokenPresence::Present, leading_trivia, trailing_trivia)
    }

    fn with_trivia_and_presence(
        kind: SyntaxKind,
        range: TextRange,
        presence: SyntaxTokenPresence,
        leading_trivia: impl IntoIterator<Item = SyntaxTrivia>,
        trailing_trivia: impl IntoIterator<Item = SyntaxTrivia>,
    ) -> Self {
        assert!(kind.is_token());

        assert!(
            presence.is_present() || range.is_empty(),
            "missing syntax tokens must be zero-width"
        );

        let token = GreenToken {
            kind,
            presence,
            width: range.len(),
            leading_trivia: TriviaList::Empty,
            trailing_trivia: TriviaList::Empty,
        };

        Self { token, start: range.start() }
            .with_leading_trivia(leading_trivia)
            .with_trailing_trivia(trailing_trivia)
    }

    /// Creates an end-of-file token at `offset`.
    pub fn end_of_file(offset: TextSize) -> Self {
        Self::new(SyntaxKind::EndOfFileToken, TextRange::empty(offset))
    }

    /// Creates a missing token with the expected `kind` at `offset`.
    ///
    /// Missing tokens have zero source width and no trivia. They can occupy
    /// typed token slots without claiming that source text was present.
    ///
    /// Panics when `kind` is not a token kind.
    pub fn missing(kind: SyntaxKind, offset: TextSize) -> Self {
        Self::with_trivia_and_presence(kind, TextRange::empty(offset), SyntaxTokenPresence::Missing, [], [])
    }

    /// Creates an invalid token covering `range`.
    pub fn invalid(range: TextRange) -> Self {
        Self::new(SyntaxKind::InvalidToken, range)
    }

    /// Reclassifies a token for a contextual syntax role while preserving its source and trivia.
    ///
    /// Panics when `kind` is not a token kind.
    pub fn with_kind(mut self, kind: SyntaxKind) -> Self {
        assert!(kind.is_token());

        self.token.kind = kind;

        self
    }

    /// Replaces the token's leading trivia. The new trivia must end where the token text starts.
    pub fn with_leading_trivia(mut self, trivia: impl IntoIterator<Item = SyntaxTrivia>) -> Self {
        let (leading_trivia, covered) = TriviaList::new(trivia);

        let start = self.start();

        assert!(
            self.is_present() || leading_trivia.is_empty(),
            "missing syntax tokens cannot carry trivia"
        );

        assert!(
            covered.is_none_or(|covered| covered.end() == start),
            "leading trivia must end at the token"
        );

        self.start = covered.map_or(start, TextRange::start);
        self.token.leading_trivia = leading_trivia;

        self
    }

    /// Replaces the token's trailing trivia. The new trivia must start where the token text ends.
    pub fn with_trailing_trivia(mut self, trivia: impl IntoIterator<Item = SyntaxTrivia>) -> Self {
        let (trailing_trivia, covered) = TriviaList::new(trivia);

        assert!(
            self.is_present() || trailing_trivia.is_empty(),
            "missing syntax tokens cannot carry trivia"
        );

        assert!(
            covered.is_none_or(|covered| covered.start() == self.end()),
            "trailing trivia must start at the token"
        );

        self.token.trailing_trivia = trailing_trivia;

        self
    }

    /// Returns this token without its position.
    pub(crate) fn into_green(self) -> GreenToken {
        self.token
    }

    /// Returns the token kind.
    pub const fn kind(&self) -> SyntaxKind {
        self.token.kind
    }

    /// Returns whether this token is the end-of-file marker.
    pub const fn is_end_of_file(&self) -> bool {
        matches!(self.token.kind, SyntaxKind::EndOfFileToken)
    }

    /// Returns this token's presence state.
    pub const fn presence(&self) -> SyntaxTokenPresence {
        self.token.presence
    }

    /// Returns whether this token corresponds to source text.
    pub const fn is_present(&self) -> bool {
        self.token.presence.is_present()
    }

    /// Returns whether this token was inserted by syntax recovery.
    pub const fn is_missing(&self) -> bool {
        self.token.presence.is_missing()
    }

    /// Returns the token source byte range, excluding trivia.
    pub fn range(&self) -> TextRange {
        self.token.range(self.start)
    }

    /// Returns the token start byte offset, excluding trivia.
    pub fn start(&self) -> TextSize {
        self.range().start()
    }

    /// Returns the token exclusive end byte offset, excluding trivia.
    pub fn end(&self) -> TextSize {
        self.range().end()
    }

    /// Returns the exact token text from `source_text`, excluding trivia.
    ///
    /// Returns `None` when the token range is outside `source_text` or does not
    /// align with UTF-8 scalar boundaries.
    pub fn text<'source>(&self, source_text: &'source str) -> Option<&'source str> {
        self.range().slice_str(source_text)
    }

    /// Returns the leading trivia attached to this token.
    pub fn leading_trivia(&self) -> impl ExactSizeIterator<Item = SyntaxTrivia> + Clone {
        self.token.leading_trivia.at(self.start)
    }

    /// Returns the trailing trivia attached to this token.
    pub fn trailing_trivia(&self) -> impl ExactSizeIterator<Item = SyntaxTrivia> + Clone {
        self.token.trailing_trivia.at(self.end())
    }

    /// Returns the source byte range covering this token and all attached trivia.
    pub fn full_range(&self) -> TextRange {
        TextRange::new(self.start, checked_add(self.start, self.token.full_width(), "token end"))
    }

    /// Appends this token's leading trivia, token text, and trailing trivia.
    ///
    /// Panics when `source_text` does not contain the token or trivia ranges.
    pub fn write_full_text(&self, source_text: &str, writer: &mut dyn Write) -> fmt::Result {
        writer.write_str(required_text(source_text, self.full_range()))
    }

    /// Returns this token's leading trivia, token text, and trailing trivia.
    ///
    /// Panics when `source_text` does not contain the token or trivia ranges.
    pub fn full_text(&self, source_text: &str) -> String {
        text_from_writer(|writer| self.write_full_text(source_text, writer))
    }
}

fn required_text(source_text: &str, range: TextRange) -> &str {
    match range.slice_str(source_text) {
        Some(text) => text,
        None => panic!("syntax range is not covered by source text"),
    }
}

/// Borrowed view of a syntax token during traversal.
///
/// Reading a view allocates nothing. [`SyntaxTokenView::to_token`] creates the token with its trivia.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SyntaxTokenView<'syntax> {
    token: &'syntax GreenToken,
    start: TextSize,
}

impl<'syntax> SyntaxTokenView<'syntax> {
    pub(crate) const fn new(token: &'syntax GreenToken, start: TextSize) -> Self {
        Self { token, start }
    }

    /// Returns the token kind.
    pub fn kind(self) -> SyntaxKind {
        self.token.kind()
    }

    /// Returns the source range of the token text, without trivia.
    pub fn range(self) -> TextRange {
        self.token.range(self.start)
    }

    /// Returns whether syntax recovery inserted this token.
    pub fn is_missing(self) -> bool {
        self.token.presence().is_missing()
    }

    /// Creates the token with its leading and trailing trivia.
    pub fn to_token(self) -> SyntaxToken {
        // The token shares its immutable trivia with the tree.
        SyntaxToken { token: self.token.clone(), start: self.start }
    }
}

#[cfg(test)]
mod tests {
    use bray_source::{TextRange, TextSize};

    use super::{SyntaxToken, SyntaxTokenPresence};
    use crate::green::{GreenElement, GreenNode};
    use crate::{SyntaxKind, SyntaxTrivia};

    #[test]
    fn contextual_reclassification_preserves_source_and_trivia() {
        let leading = SyntaxTrivia::whitespace(TextRange::new(TextSize::new(0), TextSize::new(1)));
        let trailing = SyntaxTrivia::whitespace(TextRange::new(TextSize::new(7), TextSize::new(8)));
        let range = TextRange::new(TextSize::new(1), TextSize::new(7));

        let original = SyntaxToken::with_trivia(SyntaxKind::StaticKeyword, range, [leading], [trailing]);

        let contextual = original.clone().with_kind(SyntaxKind::IdentifierToken);

        assert_eq!(
            contextual,
            SyntaxToken::with_trivia(SyntaxKind::IdentifierToken, range, [leading], [trailing])
        );

        assert_eq!(original.kind(), SyntaxKind::StaticKeyword);
    }

    #[test]
    fn tokens_carry_kind_range_and_trivia() {
        let source_text = " func\n";
        let leading = SyntaxTrivia::whitespace(TextRange::new(TextSize::ZERO, TextSize::new(1)));

        let trailing = SyntaxTrivia::whitespace(TextRange::new(TextSize::new(5), TextSize::new(6)));

        let token = SyntaxToken::with_trivia(
            SyntaxKind::FuncKeyword,
            TextRange::new(TextSize::new(1), TextSize::new(5)),
            [leading],
            [trailing],
        );

        assert_eq!(token.kind(), SyntaxKind::FuncKeyword);
        assert_eq!(token.presence(), SyntaxTokenPresence::Present);

        assert!(token.is_present());
        assert!(!token.is_missing());

        assert_eq!(token.range(), TextRange::new(TextSize::new(1), TextSize::new(5)));

        assert_eq!(token.start(), TextSize::new(1));
        assert_eq!(token.end(), TextSize::new(5));

        assert_eq!(token.text(source_text), Some("func"));
        assert!(token.leading_trivia().eq([leading]));
        assert!(token.trailing_trivia().eq([trailing]));

        assert_eq!(token.full_range(), TextRange::new(TextSize::ZERO, TextSize::new(6)));
    }

    #[test]
    fn eof_tokens_are_empty_at_offset() {
        let token = SyntaxToken::end_of_file(TextSize::new(8));

        assert_eq!(token.kind(), SyntaxKind::EndOfFileToken);

        assert!(token.is_end_of_file());
        assert!(token.is_present());
        assert!(!token.is_missing());

        assert_eq!(token.range(), TextRange::empty(TextSize::new(8)));
        assert_eq!(token.text("abcdefgh"), Some(""));
        assert_eq!(token.full_text("abcdefgh"), "");
    }

    #[test]
    fn missing_tokens_are_zero_width_recovery_tokens() {
        let token = SyntaxToken::missing(SyntaxKind::SemicolonToken, TextSize::new(4));
        let eof = SyntaxToken::end_of_file(TextSize::new(4));

        assert_eq!(token.kind(), SyntaxKind::SemicolonToken);
        assert_eq!(token.presence(), SyntaxTokenPresence::Missing);

        assert!(token.is_missing());
        assert!(!token.is_present());

        assert_eq!(token.range(), TextRange::empty(TextSize::new(4)));
        assert_eq!(token.leading_trivia().len(), 0);
        assert_eq!(token.trailing_trivia().len(), 0);
        assert_eq!(token.text("func"), Some(""));
        assert_eq!(token.full_text("func"), "");

        assert_eq!(eof.kind(), SyntaxKind::EndOfFileToken);
        assert!(!eof.is_missing());
    }

    #[test]
    fn invalid_tokens_use_invalid_kind() {
        let token = SyntaxToken::invalid(TextRange::new(TextSize::new(2), TextSize::new(5)));

        assert_eq!(token.kind(), SyntaxKind::InvalidToken);
        assert_eq!(token.text("?????"), Some("???"));
    }

    #[test]
    fn tokens_reconstruct_exact_source_text_with_trivia() {
        let source_text = "// docs\nmain ";
        let leading = SyntaxTrivia::line_comment(TextRange::new(TextSize::ZERO, TextSize::new(7)));

        let separator = SyntaxTrivia::whitespace(TextRange::new(TextSize::new(7), TextSize::new(8)));

        let token = SyntaxToken::new(SyntaxKind::IdentifierToken, TextRange::new(TextSize::new(8), TextSize::new(12)))
            .with_leading_trivia([leading, separator])
            .with_trailing_trivia([SyntaxTrivia::whitespace(TextRange::new(
                TextSize::new(12),
                TextSize::new(13),
            ))]);

        assert_eq!(token.full_text(source_text), source_text);

        let mut written_text = String::new();

        match token.write_full_text(source_text, &mut written_text) {
            Ok(()) => {}
            Err(error) => panic!("writing token text should succeed: {error:?}"),
        }

        assert_eq!(written_text, source_text);
    }

    #[test]
    fn syntax_tokens_are_send_and_sync() {
        assert_send_sync::<SyntaxToken>();
    }

    #[test]
    #[should_panic]
    fn tokens_reject_non_token_kinds() {
        let _ = SyntaxToken::new(SyntaxKind::SourceUnit, TextRange::EMPTY);
    }

    #[test]
    #[should_panic]
    fn missing_tokens_reject_trivia() {
        let _ = SyntaxToken::missing(SyntaxKind::SemicolonToken, TextSize::new(4)).with_leading_trivia([
            SyntaxTrivia::whitespace(TextRange::new(TextSize::new(3), TextSize::new(4))),
        ]);
    }

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn token_views_describe_the_token_that_they_create() {
        let range = TextRange::new(TextSize::new(5), TextSize::new(9));

        let token = SyntaxToken::with_trivia(
            SyntaxKind::FuncKeyword,
            range,
            [SyntaxTrivia::whitespace(TextRange::new(
                TextSize::new(3),
                TextSize::new(5),
            ))],
            [SyntaxTrivia::whitespace(TextRange::new(
                TextSize::new(9),
                TextSize::new(10),
            ))],
        );

        let node = GreenNode::new(SyntaxKind::SourceUnit, [GreenElement::from(token.clone())]);
        let view = node.child_tokens(TextSize::new(3)).next().expect("the node has one token");

        assert_eq!(
            (view.kind(), view.range(), view.is_missing()),
            (SyntaxKind::FuncKeyword, range, false)
        );

        assert_eq!(view.to_token(), token);
    }
}
