use std::ops::RangeInclusive;

use crate::text::{TextRange, TextSize};

/// Position in the significant tokens of a source.
///
/// A source divides into regions that alternate between its surface and its bodies. The offset counts the tokens and the
/// token text of the region before the position and skips trivia, so an edit in one body moves no position outside that
/// body. Positions have the same order as the text offsets they stand for.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StablePosition {
    region: u32,
    offset: u32,
}

impl StablePosition {
    /// The end of a region, which does not depend on what the region holds.
    const REGION_END: u32 = u32::MAX;

    const fn new(region: u32, offset: u32) -> Self {
        Self { region, offset }
    }

    /// Returns the region of the source. Even regions belong to the surface and odd regions are bodies.
    pub const fn region(self) -> u32 {
        self.region
    }

    /// Returns how far the position lies into its region.
    pub const fn offset(self) -> u32 {
        self.offset
    }

    /// Returns whether the position lies in a body.
    pub const fn is_in_body(self) -> bool {
        self.region % 2 == 1
    }
}

/// Half-open range between two stable positions of one source.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StableRange {
    start: StablePosition,
    end: StablePosition,
}

impl StableRange {
    /// Creates a range from ordered positions.
    pub fn new(start: StablePosition, end: StablePosition) -> Self {
        assert!(start <= end, "stable range starts at {start:?} after its end {end:?}");

        Self { start, end }
    }

    /// Creates an empty range at `position`.
    pub const fn empty(position: StablePosition) -> Self {
        Self { start: position, end: position }
    }

    /// Returns the start position.
    pub const fn start(self) -> StablePosition {
        self.start
    }

    /// Returns the exclusive end position.
    pub const fn end(self) -> StablePosition {
        self.end
    }

    /// Returns whether `other` lies inside this range.
    pub fn contains_range(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }
}

/// Table that maps between the text offsets and the stable positions of one source.
///
/// It is a pure function of the source text, so two snapshots with the same text agree on every position.
#[derive(Debug)]
pub struct SourceLayout {
    tokens: Box<[LayoutToken]>,
    /// The number of tokens up to the end of each region.
    region_ends: Box<[usize]>,
}

#[derive(Clone, Copy, Debug)]
struct LayoutToken {
    full_start: TextSize,
    text: TextRange,
    full_end: TextSize,
    region: u32,
    /// The offset of the gap before the token.
    offset: u32,
    ends_region: bool,
}

impl LayoutToken {
    const fn position(&self, offset: u32) -> StablePosition {
        StablePosition::new(self.region, offset)
    }

    /// The gap before the token. Its text starts one step later, so the two stay apart without leading trivia.
    const fn gap(&self) -> StablePosition {
        self.position(self.offset)
    }

    fn text_position(&self, offset: TextSize) -> StablePosition {
        self.position(self.offset + 1 + (offset.bytes() - self.text.start().bytes()))
    }

    fn text_end(&self) -> StablePosition {
        if self.ends_region {
            self.position(StablePosition::REGION_END)
        } else {
            self.text_position(self.text.end())
        }
    }

    fn gap_after(&self) -> StablePosition {
        if self.ends_region {
            self.position(StablePosition::REGION_END)
        } else {
            self.position(self.next_offset())
        }
    }

    fn next_offset(&self) -> u32 {
        self.offset + self.text.len().bytes() + 2
    }
}

impl SourceLayout {
    /// Returns the number of bodies, which have the odd regions of the source.
    pub fn body_count(&self) -> usize {
        self.tokens.last().map_or(0, |last| last.region.div_ceil(2) as usize)
    }

    /// Returns the regions of the tokens that a range covers or touches.
    pub fn touched_regions(&self, range: TextRange) -> RangeInclusive<u32> {
        let region = |index: usize| self.tokens.get(index).map(|token| token.region);

        let first = self.tokens.partition_point(|token| token.full_end < range.start());
        let end = self.tokens.partition_point(|token| token.full_start <= range.end());

        let last = end.checked_sub(1).and_then(region).unwrap_or(0);

        region(first).unwrap_or(last)..=last
    }

    /// Returns the stable form of a range that starts and ends between tokens, with the trivia around it.
    pub fn stable_full_range(&self, range: TextRange) -> StableRange {
        if range.is_empty() {
            return StableRange::empty(self.gap_at(range.start()));
        }

        full_range_of(self.covered_tokens(range))
    }

    /// Returns the tokens of a range that starts and ends between tokens and holds text or trivia.
    fn covered_tokens(&self, range: TextRange) -> &[LayoutToken] {
        // Missing tokens before the range share its start, but the range starts with a token that has an extent.
        let first = self.tokens.partition_point(|token| token.full_end <= range.start());
        let tokens = &self.tokens[first..];

        // Most nodes have few tokens, so the end is near the start.
        let mut near = 1;

        while tokens.get(near).is_some_and(|token| token.full_end < range.end()) {
            near *= 2;
        }

        let last = tokens[..tokens.len().min(near)].partition_point(|token| token.full_end < range.end());

        assert!(
            tokens.first().is_some_and(|token| token.full_start == range.start())
                && tokens.get(last).is_some_and(|token| token.full_end == range.end()),
            "{range:?} does not start and end between tokens"
        );

        &tokens[..=last]
    }

    /// Returns the position between two tokens. Between a body and the surface around it, that is a position of the body.
    fn gap_at(&self, offset: TextSize) -> StablePosition {
        let next = self.token_at(offset, |token| token.full_start);

        match next {
            Some(next) if next.region.is_multiple_of(2) => self
                .token_at(offset, |token| token.full_end)
                .filter(|last| last.region + 1 == next.region)
                .map_or_else(|| next.gap(), LayoutToken::gap_after),
            Some(next) => next.gap(),
            None => self.full_end(offset),
        }
    }

    /// Returns the stable forms of the full range and the text range of one syntax node.
    ///
    /// A node without tokens lies in the gap between two tokens. Its text range is that gap too, so the trivia there
    /// does not move it.
    pub fn stable_node_ranges(&self, full_range: TextRange, range: TextRange) -> (StableRange, StableRange) {
        if full_range.is_empty() {
            let gap = StableRange::empty(self.gap_at(full_range.start()));

            return (gap, gap);
        }

        let tokens = self.covered_tokens(full_range);

        (full_range_of(tokens), text_range_of(tokens, range))
    }

    /// Returns the stable form of a range that starts and ends in or at the text of tokens.
    pub fn stable_range(&self, range: TextRange) -> StableRange {
        text_range_of(&self.tokens, range)
    }

    /// Returns the text range that [`Self::stable_full_range`] mapped to `range`.
    pub fn full_text_range(&self, range: StableRange) -> TextRange {
        let start = self.token_of(range.start());

        let start = if range.start() == start.gap() {
            start.full_start
        } else {
            start.full_end
        };

        if range.start() == range.end() {
            return TextRange::empty(start);
        }

        let end = self.token_of(range.end());

        let end = if range.end() == end.gap() {
            end.full_start
        } else {
            end.full_end
        };

        TextRange::new(start, end)
    }

    /// Returns the text range that [`Self::stable_range`] or [`Self::stable_node_ranges`] mapped to `range`.
    pub fn text_range(&self, range: StableRange) -> TextRange {
        TextRange::new(self.text_offset(range.start()), self.text_offset(range.end()))
    }

    fn full_end(&self, offset: TextSize) -> StablePosition {
        self.token_at(offset, |token| token.full_end)
            .unwrap_or_else(|| panic!("no token ends at {offset:?}"))
            .gap_after()
    }

    /// Returns the first token with `offset` as the selected bound.
    fn token_at(&self, offset: TextSize, bound: impl Fn(&LayoutToken) -> TextSize) -> Option<&LayoutToken> {
        self.tokens
            .get(self.tokens.partition_point(|token| bound(token) < offset))
            .filter(|token| bound(token) == offset)
    }

    /// Returns the last token whose gap is not behind `position`.
    fn token_of(&self, position: StablePosition) -> &LayoutToken {
        self.region_tokens(position.region)
            .and_then(|tokens| {
                let index = tokens.partition_point(|token| token.offset <= position.offset);

                index.checked_sub(1).map(|index| &tokens[index])
            })
            .unwrap_or_else(|| panic!("{position:?} belongs to another source text"))
    }

    fn region_tokens(&self, region: u32) -> Option<&[LayoutToken]> {
        let region = region as usize;
        let end = *self.region_ends.get(region)?;
        let start = region.checked_sub(1).map_or(0, |previous| self.region_ends[previous]);

        Some(&self.tokens[start..end])
    }

    fn text_offset(&self, position: StablePosition) -> TextSize {
        let token = self.token_of(position);

        if position.offset == StablePosition::REGION_END {
            return token.text.end();
        }

        if position == token.gap() {
            return token.full_start;
        }

        position
            .offset
            .checked_sub(token.offset + 1)
            .map(|offset| TextSize::new(token.text.start().bytes() + offset))
            .filter(|offset| *offset <= token.text.end())
            .unwrap_or_else(|| panic!("{position:?} lies in no token text"))
    }
}

/// Returns the stable range from the gap before the first token to the gap after the last one.
fn full_range_of(tokens: &[LayoutToken]) -> StableRange {
    let (first, last) = tokens
        .first()
        .zip(tokens.last())
        .expect("a range with text or trivia has tokens");

    StableRange::new(first.gap(), last.gap_after())
}

/// Returns the stable form of a range that starts and ends in or at the text of `tokens`.
fn text_range_of(tokens: &[LayoutToken], range: TextRange) -> StableRange {
    let start = text_start(tokens, range.start());

    if range.is_empty() {
        return StableRange::empty(start);
    }

    StableRange::new(start, text_end(tokens, range.end()))
}

fn text_start(tokens: &[LayoutToken], offset: TextSize) -> StablePosition {
    // Tokens without text can share an offset with the token after them, which holds the text.
    let index = tokens.partition_point(|token| token.text.start() <= offset);

    let token = index
        .checked_sub(1)
        .map(|index| &tokens[index])
        .filter(|token| offset <= token.text.end())
        .unwrap_or_else(|| panic!("{offset:?} lies in no token"));

    token.text_position(offset)
}

fn text_end(tokens: &[LayoutToken], offset: TextSize) -> StablePosition {
    let token = tokens
        .get(tokens.partition_point(|token| token.text.end() < offset))
        .filter(|token| token.text.start() <= offset)
        .unwrap_or_else(|| panic!("{offset:?} lies in no token"));

    if offset == token.text.end() {
        token.text_end()
    } else {
        token.text_position(offset)
    }
}

/// Builds a [`SourceLayout`] from the tokens of a source in order.
#[derive(Debug, Default)]
pub struct SourceLayoutBuilder {
    tokens: Vec<LayoutToken>,
    /// The number of tokens up to the end of each region before the current one.
    region_ends: Vec<usize>,
}

impl SourceLayoutBuilder {
    /// Adds a token with its text and the end of its trailing trivia.
    pub fn push_token(&mut self, text: TextRange, full_end: TextSize) {
        let region = self.region();

        let (full_start, offset) = match self.tokens.last() {
            Some(last) if last.region == region => (last.full_end, last.next_offset()),
            Some(last) => (last.full_end, 0),
            None => (TextSize::ZERO, 0),
        };

        assert!(
            full_start <= text.start() && text.end() <= full_end,
            "token {text:?} does not lie between {full_start:?} and {full_end:?}"
        );

        self.tokens.push(LayoutToken {
            full_start,
            text,
            full_end,
            region,
            offset,
            ends_region: false,
        });
    }

    /// Ends the current region. The next token starts a body after the surface and the surface after a body.
    pub fn end_region(&mut self) {
        // Broken syntax can leave a region without tokens. It still counts, so bodies keep their odd numbers.
        let region = self.region();

        if let Some(last) = self.tokens.last_mut().filter(|token| token.region == region) {
            last.ends_region = true;
        }

        self.region_ends.push(self.tokens.len());
    }

    fn region(&self) -> u32 {
        u32::try_from(self.region_ends.len()).expect("a source has fewer regions than bytes")
    }

    /// Finishes the table.
    pub fn build(mut self) -> SourceLayout {
        self.region_ends.push(self.tokens.len());

        SourceLayout {
            tokens: self.tokens.into_boxed_slice(),
            region_ends: self.region_ends.into_boxed_slice(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceLayout, SourceLayoutBuilder};
    use crate::{TextRange, TextSize};

    /// Splits `text` at spaces. `|` stands for the border of a region and takes no part in the text.
    fn layout(text: &str) -> SourceLayout {
        let mut builder = SourceLayoutBuilder::default();
        let mut offset = 0;

        for (index, region) in text.split('|').enumerate() {
            if index > 0 {
                builder.end_region();
            }

            let mut rest = region;

            while !rest.is_empty() {
                let word = rest.find(' ').unwrap_or(rest.len());
                let after = rest[word..].trim_start();
                let full = rest.len() - after.len();

                builder.push_token(range(offset, offset + word), size(offset + full));
                offset += full;
                rest = after;
            }
        }

        builder.build()
    }

    fn size(offset: usize) -> TextSize {
        TextSize::try_from(offset).expect("a test source is short")
    }

    fn range(start: usize, end: usize) -> TextRange {
        TextRange::new(size(start), size(end))
    }

    #[test]
    fn body_edits_keep_positions_after_the_body() {
        let before = layout("func a |{ x |} func b");
        let after = layout("func a |{ longer body |} func b");

        assert_eq!(before.stable_range(range(13, 19)), after.stable_range(range(23, 29)));
    }

    #[test]
    fn body_edits_keep_a_range_that_contains_the_body() {
        let before = layout("func a |{ x |} func b");
        let after = layout("func a |{ longer body |} func b");

        assert_eq!(before.stable_full_range(range(0, 13)), after.stable_full_range(range(0, 23)));
    }

    #[test]
    fn edits_keep_the_range_of_the_edited_body() {
        let before = layout("const a = |1|;");
        let after = layout("const a = |22 + x|;");

        assert_eq!(before.stable_range(range(10, 11)), after.stable_range(range(10, 16)));
    }

    #[test]
    fn trivia_does_not_move_positions() {
        let before = layout("func a b");
        let after = layout("func    a b");

        assert_eq!(before.stable_range(range(5, 6)), after.stable_range(range(8, 9)));
    }

    #[test]
    fn text_ranges_survive_the_round_trip() {
        let layout = layout("func name |{ x + yy |} z");

        for (start, end) in [
            (0, 4),
            (5, 9),
            (6, 8),
            (10, 20),
            (12, 18),
            (16, 17),
            (21, 22),
            (5, 5),
        ] {
            let range = range(start, end);

            assert_eq!(layout.text_range(layout.stable_range(range)), range);
        }
    }

    #[test]
    fn a_range_touches_the_regions_of_the_tokens_beside_it() {
        let layout = layout("func name |{ x + yy |} z");

        assert_eq!(layout.touched_regions(range(0, 4)), 0..=0);
        assert_eq!(layout.touched_regions(range(12, 13)), 1..=1);
        assert_eq!(layout.touched_regions(range(19, 19)), 1..=2);
    }

    #[test]
    fn full_ranges_survive_the_round_trip() {
        let layout = layout("func name |{ x + yy |} z");

        for (start, end) in [
            (0, 5),
            (0, 10),
            (5, 21),
            (10, 19),
            (12, 19),
            (19, 22),
            (12, 12),
            (22, 22),
        ] {
            let range = range(start, end);

            assert_eq!(layout.full_text_range(layout.stable_full_range(range)), range);
        }
    }
}
