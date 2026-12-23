use crate::id::SourceId;
use crate::snapshot::SourceSnapshot;
use crate::stable::StableRange;
use crate::text::{TextRange, TextSize};

/// Place in one source that a compiler result reports.
///
/// Results outlive the text they were computed from, because an edit elsewhere in the source leaves them valid. A span
/// therefore holds stable positions, and only the current snapshot of the source can tell which text it covers.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SourceSpan {
    source_id: SourceId,
    place: Place,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Place {
    Text(TextRange),
    Stable(StableRange),
}

impl SourceSpan {
    /// Creates a span from stable positions.
    pub const fn new(source_id: SourceId, range: StableRange) -> Self {
        Self { source_id, place: Place::Stable(range) }
    }

    /// Creates a span from text offsets, for results that never outlive the text of their source.
    ///
    /// Lexing and parsing report such spans. They run again when the text changes, and they can point into trivia, which
    /// has no stable position.
    pub const fn from_text(source_id: SourceId, range: TextRange) -> Self {
        Self { source_id, place: Place::Text(range) }
    }

    /// Returns the source that contains the span.
    pub const fn source_id(self) -> SourceId {
        self.source_id
    }

    /// Returns whether the span covers no text.
    pub fn is_empty(self) -> bool {
        match self.place {
            Place::Text(range) => range.is_empty(),
            Place::Stable(range) => range.start() == range.end(),
        }
    }

    /// Returns whether `other` lies inside this span.
    pub fn contains(self, other: Self) -> bool {
        self.source_id == other.source_id
            && match (self.place, other.place) {
                (Place::Text(range), Place::Text(other)) => range.contains_range(other),
                (Place::Stable(range), Place::Stable(other)) => range.contains_range(other),
                _ => panic!("{self:?} and {other:?} use different kinds of positions"),
            }
    }

    /// Returns whether this span ends at or before the start of `other`.
    pub fn precedes(self, other: Self) -> bool {
        self.source_id == other.source_id
            && match (self.place, other.place) {
                (Place::Text(range), Place::Text(other)) => range.end() <= other.start(),
                (Place::Stable(range), Place::Stable(other)) => range.end() <= other.start(),
                _ => panic!("{self:?} and {other:?} use different kinds of positions"),
            }
    }

    /// Returns the empty span at the start of this one.
    pub const fn at_start(self) -> Self {
        let place = match self.place {
            Place::Text(range) => Place::Text(TextRange::empty(range.start())),
            Place::Stable(range) => Place::Stable(StableRange::empty(range.start())),
        };

        Self { source_id: self.source_id, place }
    }

    /// Returns the empty span at the end of this one.
    pub const fn at_end(self) -> Self {
        let place = match self.place {
            Place::Text(range) => Place::Text(TextRange::empty(range.end())),
            Place::Stable(range) => Place::Stable(StableRange::empty(range.end())),
        };

        Self { source_id: self.source_id, place }
    }

    /// Returns the text of a span that was made from text, which needs no source to resolve.
    pub const fn text(self) -> Option<TextSpan> {
        match self.place {
            Place::Text(range) => Some(TextSpan::new(self.source_id, range)),
            Place::Stable(_) => None,
        }
    }

    /// Returns the text that the span covers in `source`.
    pub fn resolve(self, source: &SourceSnapshot) -> TextSpan {
        assert_eq!(self.source_id, source.source_id(), "a span belongs to its own source");

        let range = match self.place {
            Place::Text(range) => range,
            Place::Stable(range) => source.layout().text_range(range),
        };

        TextSpan::new(self.source_id, range)
    }
}

/// Byte range in the text of one source snapshot.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TextSpan {
    source_id: SourceId,
    range: TextRange,
}

impl TextSpan {
    /// Creates a span from a source snapshot identity and byte range.
    pub const fn new(source_id: SourceId, range: TextRange) -> Self {
        Self { source_id, range }
    }

    /// Creates an empty span at `offset`.
    pub const fn empty(source_id: SourceId, offset: TextSize) -> Self {
        Self { source_id, range: TextRange::empty(offset) }
    }

    /// Returns the source snapshot identity.
    pub const fn source_id(self) -> SourceId {
        self.source_id
    }

    /// Returns the byte range inside the source snapshot.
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

    /// Returns the byte length of the span.
    pub const fn len(self) -> TextSize {
        self.range.len()
    }

    /// Returns whether the span covers no bytes.
    pub const fn is_empty(self) -> bool {
        self.range.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::TextSpan;
    use crate::{SourceId, TextRange, TextSize};

    #[test]
    fn text_spans_pair_source_snapshot_id_with_byte_range() {
        let source_id = SourceId::new(3);
        let range = TextRange::new(TextSize::new(2), TextSize::new(9));
        let span = TextSpan::new(source_id, range);

        assert_eq!(span.source_id(), source_id);
        assert_eq!(span.range(), range);
        assert_eq!(span.start(), TextSize::new(2));
        assert_eq!(span.end(), TextSize::new(9));
        assert_eq!(span.len(), TextSize::new(7));
    }

    #[test]
    fn text_spans_are_compact_copyable_values() {
        assert_eq!(size_of::<TextSpan>(), 12);

        let span = TextSpan::empty(SourceId::new(1), TextSize::new(4));
        let copied = span;

        assert_eq!(copied, span);
        assert!(copied.is_empty());
    }
}
