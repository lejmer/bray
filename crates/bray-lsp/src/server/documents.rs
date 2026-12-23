use std::sync::Arc;

use bray_source::{LineIndex, SourceVersion};

use crate::model::{ContentChange, Position};
use crate::workspace::{DocumentSnapshot, WorkspaceError, edited_text, lsp_position, source_version};

/// An open document as the client sees it, which can be ahead of the workspace.
pub(super) struct OpenDocument {
    pub(super) version: SourceVersion,
    pub(super) text: Arc<str>,
    /// The latest snapshot that already holds the results that completion needs.
    checked: Option<DocumentSnapshot>,
}

impl OpenDocument {
    pub(super) fn open(version: i64, text: String) -> Result<Self, WorkspaceError> {
        Ok(Self {
            version: source_version(version)?,
            text: Arc::from(text),
            checked: None,
        })
    }

    pub(super) fn edit(&mut self, version: i64, edits: &[ContentChange]) -> Result<(), WorkspaceError> {
        let version = source_version(version)?;

        if version <= self.version {
            return Err(WorkspaceError::NonIncreasingVersion { current: self.version.raw(), actual: version.raw() });
        }

        self.text = edited_text(&self.text, edits)?;
        self.version = version;

        Ok(())
    }

    /// Records a snapshot whose document has been checked. Returns the snapshot that is no longer needed.
    pub(super) fn checked(&mut self, snapshot: DocumentSnapshot) -> Option<DocumentSnapshot> {
        let generation = |snapshot: &DocumentSnapshot| snapshot.compilation_revision.generation;

        // A completion that an old snapshot answered can end after the diagnostics of a new one.
        if self
            .checked
            .as_ref()
            .is_none_or(|checked| generation(checked) < generation(&snapshot))
        {
            self.checked.replace(snapshot)
        } else {
            Some(snapshot)
        }
    }

    /// Returns the latest checked snapshot in which `cursor` still has a place, and that place.
    pub(super) fn checked_at(&self, cursor: &Cursor) -> Option<(DocumentSnapshot, Position)> {
        let checked = self.checked.as_ref()?;
        let position = cursor.in_snapshot(checked)?;

        // The query shares the snapshot, which the next one may replace meanwhile.
        Some((checked.clone(), position))
    }

    pub(super) fn cursor(&self, position: Position) -> Cursor {
        Cursor {
            version: self.version,
            text: Arc::clone(&self.text),
            position,
        }
    }
}

/// A position in one version of a document, for a request that another version can answer as well.
///
/// What completion offers depends on the code around the word at the cursor, not on the word itself, because the
/// client filters the list by the word. So a list stays valid while only that word differs. Any other difference can
/// change the scope, the expected type or the receiver at the cursor, and then the list is not used.
pub(super) struct Cursor {
    version: SourceVersion,
    text: Arc<str>,
    position: Position,
}

impl Cursor {
    /// Returns the same place in the text of `snapshot`, if only the word at the cursor differs.
    pub(super) fn in_snapshot(&self, snapshot: &DocumentSnapshot) -> Option<Position> {
        // The snapshot's text can lack a byte order mark that the client sent, so equal versions decide first.
        if self.version.raw() == snapshot.revision {
            return Some(self.position);
        }

        self.in_text(snapshot.compilation.source(snapshot.source_id)?.text())
    }

    /// Returns the same place in another version's text, if only the word at the cursor differs.
    pub(super) fn in_text(&self, other: &str) -> Option<Position> {
        let cursor = LineIndex::new(&self.text)
            .ok()?
            .offset_for_lsp_position(lsp_position(self.position))?;

        let (before, after) = self.text.split_at_checked(usize::try_from(cursor.bytes()).ok()?)?;

        let unchanged_before = before.trim_end_matches(is_word_character);
        let unchanged_after = after.trim_start_matches(is_word_character);
        let word = other.strip_prefix(unchanged_before)?.strip_suffix(unchanged_after)?;

        if !word.chars().all(is_word_character) {
            return None;
        }

        let typed = &before[unchanged_before.len()..];

        // The word can be shorter in the other text.
        let kept = word.chars().take(typed.chars().count());

        Some(Position {
            line: self.position.line,
            character: self.position.character - utf16_length(typed.chars()) + utf16_length(kept),
        })
    }
}

fn is_word_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Returns the length of `characters` in the units that the protocol counts columns in.
fn utf16_length(characters: impl Iterator<Item = char>) -> u32 {
    characters
        .map(|character| {
            if character.len_utf16() == 1 {
                1
            } else {
                2
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::OpenDocument;
    use crate::model::Position;

    #[test]
    fn a_cursor_moves_with_the_word_that_it_is_in() {
        for (text, other, expected) in [
            ("let a = cou|;", "let a = ;", Some(8)),
            ("let a = cou|;", "let a = co;", Some(10)),
            ("let a = c|;", "let a = count;", Some(9)),
            ("let a = co|unt;", "let a = c;", Some(9)),
            ("order.c|", "order.", Some(6)),
            ("let ä = ää|;", "let ä = ä;", Some(9)),
        ] {
            assert_eq!(column_in(text, other), expected, "{text:?} in {other:?}");
        }
    }

    #[test]
    fn a_cursor_has_no_place_in_a_text_that_differs_outside_its_word() {
        for (text, other) in [
            ("order.|", "order"),
            ("order.c|", "order"),
            ("let a = b |", "let a = b"),
            ("call(a, b|)", "call(b)"),
            ("let a = b|;", "let c = b;"),
            ("let a = b|;", "let a = b + c;"),
        ] {
            assert_eq!(column_in(text, other), None, "{text:?} in {other:?}");
        }
    }

    /// Returns the column in `other` of the cursor that a `|` marks in `text`.
    fn column_in(text: &str, other: &str) -> Option<u32> {
        let column = text
            .find('|')
            .map(|offset| text[..offset].chars().count())
            .and_then(|column| u32::try_from(column).ok())
            .unwrap_or_else(|| panic!("{text:?} should mark the cursor"));

        let document = OpenDocument::open(1, text.replace('|', ""))
            .unwrap_or_else(|error| panic!("the document should open: {error:?}"));

        document
            .cursor(Position { line: 0, character: column })
            .in_text(other)
            .map(|position| position.character)
    }
}
