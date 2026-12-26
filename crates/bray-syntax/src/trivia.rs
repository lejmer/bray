use std::slice;
use std::sync::Arc;

use bray_source::{TextRange, TextSize};

use crate::SyntaxKind;
use crate::green::checked_add;

/// Trivia attached to a syntax token.
///
/// Trivia stores a kind and source byte range. Text is resolved from immutable
/// source text by range, avoiding duplicated whitespace and comment spelling.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SyntaxTrivia {
    kind: SyntaxKind,
    range: TextRange,
}

impl SyntaxTrivia {
    /// Creates trivia of a trivia syntax kind.
    ///
    /// Panics when `kind` is not a trivia kind.
    pub fn new(kind: SyntaxKind, range: TextRange) -> Self {
        assert!(kind.is_trivia());

        Self { kind, range }
    }

    /// Creates whitespace trivia.
    pub fn whitespace(range: TextRange) -> Self {
        Self::new(SyntaxKind::WhitespaceTrivia, range)
    }

    /// Creates line comment trivia.
    pub fn line_comment(range: TextRange) -> Self {
        Self::new(SyntaxKind::LineCommentTrivia, range)
    }

    /// Creates block comment trivia.
    pub fn block_comment(range: TextRange) -> Self {
        Self::new(SyntaxKind::BlockCommentTrivia, range)
    }

    /// Creates line documentation comment trivia.
    pub fn documentation_line_comment(range: TextRange) -> Self {
        Self::new(SyntaxKind::DocumentationLineCommentTrivia, range)
    }

    /// Creates block documentation comment trivia.
    pub fn documentation_block_comment(range: TextRange) -> Self {
        Self::new(SyntaxKind::DocumentationBlockCommentTrivia, range)
    }

    /// Returns the trivia kind.
    pub const fn kind(self) -> SyntaxKind {
        self.kind
    }

    /// Returns the trivia source byte range.
    pub const fn range(self) -> TextRange {
        self.range
    }

    /// Returns the start byte offset.
    pub const fn start(self) -> TextSize {
        self.range.start()
    }

    /// Returns the exclusive end byte offset.
    pub const fn end(self) -> TextSize {
        self.range.end()
    }

    /// Returns the exact trivia text from `source_text`.
    ///
    /// Returns `None` when the trivia range is outside `source_text` or does
    /// not align with UTF-8 scalar boundaries.
    pub fn text(self, source_text: &str) -> Option<&str> {
        self.range.slice_str(source_text)
    }
}

/// The trivia before or after a token, without its position.
///
/// Most tokens have at most one trivia on a side, so that needs no allocation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum TriviaList {
    Empty,
    One(TriviaWidth),
    Many(Arc<[TriviaWidth]>),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct TriviaWidth {
    kind: SyntaxKind,
    width: TextSize,
}

impl TriviaList {
    /// Creates a list from trivia that follow each other in the source, and returns the range that they cover.
    pub(crate) fn new(trivia: impl IntoIterator<Item = SyntaxTrivia>) -> (Self, Option<TextRange>) {
        let mut covered = None::<TextRange>;

        let mut widths = trivia.into_iter().map(|trivia| {
            let start = covered.map_or(trivia.start(), TextRange::start);

            assert!(
                covered.is_none_or(|covered| covered.end() == trivia.start()),
                "the trivia of a token follow each other"
            );

            covered = Some(TextRange::new(start, trivia.end()));

            TriviaWidth { kind: trivia.kind(), width: trivia.range().len() }
        });

        let list = match (widths.next(), widths.next()) {
            (None, _) => Self::Empty,
            (Some(only), None) => Self::One(only),
            (Some(first), Some(second)) => Self::Many([first, second].into_iter().chain(widths).collect()),
        };

        (list, covered)
    }

    fn as_slice(&self) -> &[TriviaWidth] {
        match self {
            Self::Empty => &[],
            Self::One(only) => slice::from_ref(only),
            Self::Many(all) => all,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    /// Returns the width of all trivia together.
    pub(crate) fn width(&self) -> TextSize {
        self.as_slice()
            .iter()
            .fold(TextSize::ZERO, |width, trivia| checked_add(width, trivia.width, "trivia width"))
    }

    /// Returns the trivia of a list that begins at `start`.
    pub(crate) fn at(&self, start: TextSize) -> impl ExactSizeIterator<Item = SyntaxTrivia> + Clone {
        let mut end = start;

        self.as_slice().iter().map(move |trivia| {
            let start = end;

            end = checked_add(start, trivia.width, "trivia end");

            SyntaxTrivia::new(trivia.kind, TextRange::new(start, end))
        })
    }
}

#[cfg(test)]
mod tests {
    use bray_source::{TextRange, TextSize};

    use super::{SyntaxTrivia, TriviaList};
    use crate::SyntaxKind;

    #[test]
    fn trivia_carries_kind_and_range() {
        let source_text = "abc\t ";
        let range = TextRange::new(TextSize::new(3), TextSize::new(5));
        let trivia = SyntaxTrivia::whitespace(range);

        assert_eq!(trivia.kind(), SyntaxKind::WhitespaceTrivia);
        assert_eq!(trivia.range(), range);
        assert_eq!(trivia.start(), TextSize::new(3));
        assert_eq!(trivia.end(), TextSize::new(5));
        assert_eq!(trivia.text(source_text), Some("\t "));
    }

    #[test]
    fn documentation_comment_trivia_has_distinct_kinds() {
        let line = SyntaxTrivia::documentation_line_comment(TextRange::new(TextSize::new(0), TextSize::new(8)));

        let block = SyntaxTrivia::documentation_block_comment(TextRange::new(TextSize::new(9), TextSize::new(20)));

        assert_eq!(line.kind(), SyntaxKind::DocumentationLineCommentTrivia);
        assert_eq!(block.kind(), SyntaxKind::DocumentationBlockCommentTrivia);
    }

    #[test]
    fn trivia_lists_return_their_trivia_at_any_position() {
        let range = |start, end| TextRange::new(TextSize::new(start), TextSize::new(end));

        let trivia = [
            SyntaxTrivia::whitespace(range(3, 5)),
            SyntaxTrivia::line_comment(range(5, 9)),
            SyntaxTrivia::whitespace(range(9, 10)),
        ];

        for count in 0..=trivia.len() {
            let (list, covered) = TriviaList::new(trivia[..count].iter().copied());

            assert_eq!(list.at(TextSize::new(3)).collect::<Vec<_>>(), &trivia[..count]);
            assert_eq!(covered.map_or(TextSize::ZERO, TextRange::len), list.width());

            let moved = list.at(TextSize::new(13)).map(SyntaxTrivia::range).collect::<Vec<_>>();

            assert_eq!(moved, &[range(13, 15), range(15, 19), range(19, 20)][..count]);
        }
    }

    #[test]
    #[should_panic(expected = "follow each other")]
    fn trivia_lists_reject_gaps() {
        let _ = TriviaList::new(
            [0, 2]
                .map(|start| SyntaxTrivia::whitespace(TextRange::new(TextSize::new(start), TextSize::new(start + 1)))),
        );
    }

    #[test]
    fn syntax_trivia_is_send_and_sync() {
        assert_send_sync::<SyntaxTrivia>();
    }

    #[test]
    #[should_panic]
    fn trivia_rejects_non_trivia_kinds() {
        let _ = SyntaxTrivia::new(SyntaxKind::IdentifierToken, TextRange::EMPTY);
    }

    fn assert_send_sync<T: Send + Sync>() {}
}
