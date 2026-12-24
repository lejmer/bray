use crate::newline::{SourceLineBreakKind, SourceNewlinePolicy};
use crate::text::{TextRange, TextSize, TextSizeOverflow};

/// One-based source line and Unicode-scalar column.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LineColumn {
    line: u32,
    column: u32,
}

impl LineColumn {
    /// Creates a one-based line and column pair.
    ///
    /// Panics if either value is zero, which indicates a compiler invariant
    /// violation.
    pub const fn new(line: u32, column: u32) -> Self {
        assert!(line > 0);
        assert!(column > 0);

        Self { line, column }
    }

    /// Returns the one-based line number.
    pub const fn line(self) -> u32 {
        self.line
    }

    /// Returns the one-based Unicode-scalar column.
    pub const fn column(self) -> u32 {
        self.column
    }
}

/// Zero-based LSP position using UTF-16 code units for the character value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LspPosition {
    line: u32,
    character: u32,
}

impl LspPosition {
    /// Creates a zero-based LSP position.
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }

    /// Returns the zero-based LSP line.
    pub const fn line(self) -> u32 {
        self.line
    }

    /// Returns the zero-based LSP UTF-16 character offset.
    pub const fn character(self) -> u32 {
        self.character
    }
}

/// Derived index that maps UTF-8 byte offsets to line-column and LSP positions.
///
/// The index preserves source text offsets exactly. LF and CRLF are accepted
/// source line breaks. A lone CR is still indexed as a recovery line break so
/// diagnostics after an invalid line ending stay aligned with editor line
/// numbers.
///
/// Most source characters take one byte, one Unicode scalar and one UTF-16 code unit. The index keeps only the
/// characters that differ, so its size does not grow with the length of ASCII lines.
#[derive(Debug, Eq, PartialEq)]
pub struct LineIndex {
    lines: Vec<LineBounds>,
    wide_characters: Vec<WideCharacter>,
}

impl LineIndex {
    /// Builds a line index for UTF-8 source text.
    ///
    /// A [`SourceSnapshot`](crate::SourceSnapshot) already offers the index of its text.
    pub fn new(text: &str) -> Result<Self, TextSizeOverflow> {
        let text_len = TextSize::try_from(text.len())?;
        let newline_policy = SourceNewlinePolicy::DEFAULT;

        let mut lines = Vec::new();
        let mut wide_characters = Vec::new();
        let mut line_start = TextSize::ZERO;
        let mut count = CharacterCount::default();
        let mut counted_end = TextSize::ZERO;
        let mut characters = text.char_indices().peekable();

        while let Some((byte_index, character)) = characters.next() {
            let offset = TextSize::try_from(byte_index)?;
            let next_character = characters.peek().map(|(_, next_character)| *next_character);

            if let Some(line_break) = source_line_break(newline_policy, character, next_character) {
                lines.push(LineBounds { start: line_start, end: offset });

                if line_break.consumes_next_character {
                    let _line_feed = characters.next();
                }

                line_start = TextSize::try_from(byte_index + line_break.byte_len)?;
            } else if !character.is_ascii() {
                let end = TextSize::try_from(byte_index + character.len_utf8())?;
                let utf16_len = TextSize::try_from(character.len_utf16())?.bytes();
                let before = count.after_ascii(offset.bytes() - counted_end.bytes());

                count = CharacterCount {
                    scalars: before.scalars + 1,
                    utf16_units: before.utf16_units + utf16_len,
                };

                counted_end = end;

                wide_characters.push(WideCharacter { start: offset, end, utf16_len, count });
            }
        }

        lines.push(LineBounds { start: line_start, end: text_len });

        Ok(Self { lines, wide_characters })
    }

    /// Returns the number of lines in the indexed text.
    pub const fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Returns the start byte offset for a zero-based line.
    pub fn line_start(&self, line: u32) -> Option<TextSize> {
        let index = usize::try_from(line).ok()?;

        self.lines.get(index).map(|line| line.start)
    }

    /// Returns the one-based source line and column for a byte offset.
    pub fn line_column(&self, offset: TextSize) -> Option<LineColumn> {
        self.position(offset).map(|position| position.line_column)
    }

    /// Returns the zero-based LSP UTF-16 position for a byte offset.
    pub fn lsp_position(&self, offset: TextSize) -> Option<LspPosition> {
        self.position(offset).map(|position| position.lsp_position)
    }

    /// Returns the UTF-8 byte offset for a zero-based LSP UTF-16 position.
    ///
    /// Returns `None` when the line does not exist, the UTF-16 character value
    /// falls inside a surrogate pair, or the position is beyond the line end.
    pub fn offset_for_lsp_position(&self, position: LspPosition) -> Option<TextSize> {
        let line = self.lines.get(usize::try_from(position.line()).ok()?)?;

        let target = self.count_before(line.start)?.utf16_units.checked_add(position.character())?;

        let index = self.wide_characters.partition_point(|wide| wide.count.utf16_units <= target);

        if let Some(next) = self.wide_characters.get(index)
            && next.count.utf16_units - next.utf16_len < target
        {
            return None;
        }

        let (end, count) = self.counted_before(index);

        let offset = end.checked_add(TextSize::new(target - count.utf16_units))?;

        (offset <= line.end).then_some(offset)
    }

    /// Returns the source text range covered by a zero-based LSP UTF-16 range.
    pub fn text_range_for_lsp_range(&self, start: LspPosition, end: LspPosition) -> Option<TextRange> {
        if start > end {
            return None;
        }

        TextRange::try_new(self.offset_for_lsp_position(start)?, self.offset_for_lsp_position(end)?)
    }

    fn position(&self, offset: TextSize) -> Option<ResolvedPosition> {
        let line_index = self.line_index_for_offset(offset)?;
        let line = self.lines.get(line_index)?;

        // Such an offset lies inside a line break or behind the end of the text.
        if offset > line.end {
            return None;
        }

        let line_number = u32::try_from(line_index).ok()?;
        let line_start = self.count_before(line.start)?;
        let count = self.count_before(offset)?;

        Some(ResolvedPosition {
            line_column: LineColumn::new(
                line_number.checked_add(1)?,
                (count.scalars - line_start.scalars).checked_add(1)?,
            ),
            lsp_position: LspPosition::new(line_number, count.utf16_units - line_start.utf16_units),
        })
    }

    /// Counts the characters before `offset`, or returns `None` when it lies inside a character.
    fn count_before(&self, offset: TextSize) -> Option<CharacterCount> {
        let index = self.wide_characters.partition_point(|wide| wide.end <= offset);

        if self.wide_characters.get(index).is_some_and(|next| next.start < offset) {
            return None;
        }

        let (end, count) = self.counted_before(index);

        Some(count.after_ascii(offset.bytes() - end.bytes()))
    }

    /// Returns the end of the last wide character before `index` and the characters up to there.
    fn counted_before(&self, index: usize) -> (TextSize, CharacterCount) {
        index
            .checked_sub(1)
            .map_or((TextSize::ZERO, CharacterCount::default()), |index| {
                let wide = &self.wide_characters[index];

                (wide.end, wide.count)
            })
    }

    fn line_index_for_offset(&self, offset: TextSize) -> Option<usize> {
        match self.lines.binary_search_by_key(&offset, |line| line.start) {
            Ok(index) => Some(index),
            Err(0) => None,
            Err(index) => Some(index - 1),
        }
    }
}

fn source_line_break(
    newline_policy: SourceNewlinePolicy,
    character: char,
    next_character: Option<char>,
) -> Option<IndexedLineBreak> {
    if character == '\r' && next_character != Some('\n') {
        return Some(IndexedLineBreak::new(1, false));
    }

    let line_break_kind = newline_policy.line_break_kind(character, next_character)?;
    let consumes_next_character = line_break_kind == SourceLineBreakKind::CarriageReturnLineFeed;

    Some(IndexedLineBreak::new(line_break_kind.byte_len(), consumes_next_character))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct IndexedLineBreak {
    byte_len: usize,
    consumes_next_character: bool,
}

impl IndexedLineBreak {
    const fn new(byte_len: usize, consumes_next_character: bool) -> Self {
        Self { byte_len, consumes_next_character }
    }
}

/// Text of one line without its line break.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LineBounds {
    start: TextSize,
    end: TextSize,
}

/// Character whose UTF-8 encoding takes more than one byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct WideCharacter {
    start: TextSize,
    end: TextSize,
    utf16_len: u32,
    /// All characters of the source up to and including this one.
    count: CharacterCount,
}

/// Size of a stretch of source text in Unicode scalars and in UTF-16 code units.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct CharacterCount {
    scalars: u32,
    utf16_units: u32,
}

impl CharacterCount {
    const fn after_ascii(self, characters: u32) -> Self {
        Self {
            scalars: self.scalars + characters,
            utf16_units: self.utf16_units + characters,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ResolvedPosition {
    line_column: LineColumn,
    lsp_position: LspPosition,
}

#[cfg(test)]
mod tests {
    use super::{LineColumn, LineIndex, LspPosition};
    use crate::{TextRange, TextSize};

    #[test]
    fn line_index_maps_utf8_offsets_to_line_columns() {
        let index = line_index("aé\n𝄞b");

        assert_eq!(index.line_count(), 2);
        assert_eq!(index.line_start(0), Some(TextSize::new(0)));
        assert_eq!(index.line_start(1), Some(TextSize::new(4)));

        assert_eq!(index.line_column(TextSize::new(0)), Some(LineColumn::new(1, 1)));

        assert_eq!(index.line_column(TextSize::new(1)), Some(LineColumn::new(1, 2)));

        assert_eq!(index.line_column(TextSize::new(3)), Some(LineColumn::new(1, 3)));

        assert_eq!(index.line_column(TextSize::new(4)), Some(LineColumn::new(2, 1)));

        assert_eq!(index.line_column(TextSize::new(8)), Some(LineColumn::new(2, 2)));

        assert_eq!(index.line_column(TextSize::new(9)), Some(LineColumn::new(2, 3)));
    }

    #[test]
    fn line_index_maps_offsets_to_lsp_utf16_positions() {
        let index = line_index("aé\n𝄞b");

        assert_eq!(index.lsp_position(TextSize::new(0)), Some(LspPosition::new(0, 0)));

        assert_eq!(index.lsp_position(TextSize::new(1)), Some(LspPosition::new(0, 1)));

        assert_eq!(index.lsp_position(TextSize::new(3)), Some(LspPosition::new(0, 2)));

        assert_eq!(index.lsp_position(TextSize::new(4)), Some(LspPosition::new(1, 0)));

        assert_eq!(index.lsp_position(TextSize::new(8)), Some(LspPosition::new(1, 2)));

        assert_eq!(index.lsp_position(TextSize::new(9)), Some(LspPosition::new(1, 3)));
    }

    #[test]
    fn line_index_maps_lsp_utf16_positions_to_offsets() {
        let index = line_index("a𝄞b\né");

        assert_eq!(index.offset_for_lsp_position(LspPosition::new(0, 0)), Some(TextSize::new(0)));

        assert_eq!(index.offset_for_lsp_position(LspPosition::new(0, 1)), Some(TextSize::new(1)));

        assert_eq!(index.offset_for_lsp_position(LspPosition::new(0, 2)), None);

        assert_eq!(index.offset_for_lsp_position(LspPosition::new(0, 3)), Some(TextSize::new(5)));

        assert_eq!(index.offset_for_lsp_position(LspPosition::new(0, 4)), Some(TextSize::new(6)));

        assert_eq!(index.offset_for_lsp_position(LspPosition::new(1, 0)), Some(TextSize::new(7)));

        assert_eq!(index.offset_for_lsp_position(LspPosition::new(1, 1)), Some(TextSize::new(9)));
    }

    #[test]
    fn line_index_maps_lsp_utf16_ranges_to_text_ranges() {
        let index = line_index("a𝄞b\né");

        assert_eq!(
            index.text_range_for_lsp_range(LspPosition::new(0, 1), LspPosition::new(0, 3)),
            Some(TextRange::new(TextSize::new(1), TextSize::new(5)))
        );

        assert_eq!(
            index.text_range_for_lsp_range(LspPosition::new(0, 2), LspPosition::new(0, 3)),
            None
        );

        assert_eq!(
            index.text_range_for_lsp_range(LspPosition::new(1, 0), LspPosition::new(0, 0)),
            None
        );
    }

    #[test]
    fn line_index_rejects_offsets_inside_utf8_codepoints() {
        let index = line_index("aé\n𝄞b");

        assert_eq!(index.line_column(TextSize::new(2)), None);
        assert_eq!(index.lsp_position(TextSize::new(6)), None);
    }

    #[test]
    fn line_index_tracks_empty_final_line_after_newline() {
        let index = line_index("a\n");

        assert_eq!(index.line_count(), 2);

        assert_eq!(index.line_column(TextSize::new(2)), Some(LineColumn::new(2, 1)));

        assert_eq!(index.lsp_position(TextSize::new(2)), Some(LspPosition::new(1, 0)));
    }

    #[test]
    fn line_index_treats_crlf_as_one_line_break() {
        let index = line_index("a\r\nb");

        assert_eq!(index.line_count(), 2);

        assert_eq!(index.line_column(TextSize::new(1)), Some(LineColumn::new(1, 2)));

        assert_eq!(index.line_column(TextSize::new(3)), Some(LineColumn::new(2, 1)));

        assert_eq!(index.lsp_position(TextSize::new(3)), Some(LspPosition::new(1, 0)));
    }

    #[test]
    fn line_index_recovers_lone_cr_as_a_line_break() {
        let index = line_index("a\rb");

        assert_eq!(index.line_count(), 2);

        assert_eq!(index.line_column(TextSize::new(1)), Some(LineColumn::new(1, 2)));

        assert_eq!(index.line_column(TextSize::new(2)), Some(LineColumn::new(2, 1)));

        assert_eq!(index.lsp_position(TextSize::new(2)), Some(LspPosition::new(1, 0)));
    }

    #[test]
    fn line_index_handles_mixed_newline_spellings() {
        let index = line_index("a\nb\r\nc\rd");

        assert_eq!(index.line_count(), 4);
        assert_eq!(index.line_start(0), Some(TextSize::new(0)));
        assert_eq!(index.line_start(1), Some(TextSize::new(2)));
        assert_eq!(index.line_start(2), Some(TextSize::new(5)));
        assert_eq!(index.line_start(3), Some(TextSize::new(7)));

        assert_eq!(index.line_column(TextSize::new(5)), Some(LineColumn::new(3, 1)));

        assert_eq!(index.line_column(TextSize::new(6)), Some(LineColumn::new(3, 2)));

        assert_eq!(index.line_column(TextSize::new(7)), Some(LineColumn::new(4, 1)));
    }

    #[test]
    fn line_index_agrees_with_counted_characters() {
        let text = "a𝄞é\r\n\n→b𝄞𝄞\rplain ascii\né";
        let index = line_index(text);

        let mut line = 0;
        let mut line_start = 0;

        for offset in 0..=text.len() + 1 {
            let position = TextSize::try_from(offset).unwrap_or_else(|error| panic!("test offset must fit: {error:?}"));

            let is_inside_line_break =
                text.get(..offset).is_some_and(|before| before.ends_with('\r')) && text[offset..].starts_with('\n');

            if !text.is_char_boundary(offset) || is_inside_line_break {
                assert_eq!(index.lsp_position(position), None, "offset {offset}");
                assert_eq!(index.line_column(position), None, "offset {offset}");

                continue;
            }

            if offset > 0 && matches!(text.as_bytes()[offset - 1], b'\r' | b'\n') {
                line += 1;
                line_start = offset;
            }

            let before = &text[line_start..offset];
            let expected = LspPosition::new(line, before.encode_utf16().count() as u32);

            assert_eq!(index.lsp_position(position), Some(expected), "offset {offset}");
            assert_eq!(index.offset_for_lsp_position(expected), Some(position), "offset {offset}");

            assert_eq!(
                index.line_column(position),
                Some(LineColumn::new(line + 1, before.chars().count() as u32 + 1)),
                "offset {offset}"
            );

            if matches!(text.as_bytes().get(offset), None | Some(b'\r' | b'\n')) {
                let past_line_end = LspPosition::new(line, expected.character() + 1);

                assert_eq!(index.offset_for_lsp_position(past_line_end), None, "offset {offset}");
            }
        }
    }

    fn line_index(text: &str) -> LineIndex {
        match LineIndex::new(text) {
            Ok(index) => index,
            Err(error) => panic!("test source should fit in TextSize: {error:?}"),
        }
    }
}
