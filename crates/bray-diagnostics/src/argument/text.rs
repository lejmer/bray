use std::fmt::{self, Display, Formatter};

/// Maximum number of characters in a source snippet, including the omission marker.
const SNIPPET_CHARACTERS: usize = 80;

/// A source name or project identity that a diagnostic names.
///
/// Names identify declarations, members, packages, products, targets, tools, and similar
/// constructs, including names a user wrote that do not resolve. Producers create them from
/// the names and identities they hold, never from prose. Source code and free-form input
/// belong in a [`DiagnosticSnippet`].
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticName(Box<str>);

impl DiagnosticName {
    /// Creates a name from its exact source or project spelling.
    pub fn new(name: &str) -> Self {
        Self(name.into())
    }

    /// Creates the qualified name that joins `path` with `.` separators.
    pub fn qualified(path: &[Self]) -> Self {
        let path = path.iter().map(Self::as_str).collect::<Vec<_>>().join(".");

        Self(path.into())
    }

    /// Returns the exact name spelling.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Exact spelling from source, a command line, or an external artifact embedded in a message.
///
/// Construction applies the shared snippet formatter. The bounded form keeps at most 80
/// characters, ends before the first line break, and marks omitted text with `…`. Messages
/// embed only the bounded form. Structured output such as JSON keeps the complete source.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticSnippet {
    bounded: Box<str>,
    source: Box<str>,
}

impl DiagnosticSnippet {
    /// Creates a snippet of `source` and its bounded message form.
    pub fn new(source: &str) -> Self {
        Self {
            bounded: bounded_snippet(source).into(),
            source: source.into(),
        }
    }

    /// Returns the bounded form that messages embed.
    pub fn bounded(&self) -> &str {
        &self.bounded
    }

    /// Returns the complete spelling for structured output.
    pub fn source(&self) -> &str {
        &self.source
    }
}

/// Text reported by an external tool or library.
///
/// Renderers present foreign text as quoted tool output, never as message prose.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticForeignText(Box<str>);

impl DiagnosticForeignText {
    /// Creates foreign text from the exact report of an external tool or library.
    pub fn new(text: &str) -> Self {
        Self(text.into())
    }

    /// Returns the exact reported text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Display for DiagnosticName {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Display for DiagnosticSnippet {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.bounded)
    }
}

impl PartialEq<str> for DiagnosticName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for DiagnosticName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<str> for DiagnosticSnippet {
    fn eq(&self, other: &str) -> bool {
        self.source() == other
    }
}

impl PartialEq<&str> for DiagnosticSnippet {
    fn eq(&self, other: &&str) -> bool {
        self.source() == *other
    }
}

impl From<&DiagnosticName> for String {
    fn from(name: &DiagnosticName) -> Self {
        name.as_str().to_owned()
    }
}

impl From<&DiagnosticSnippet> for String {
    /// Converts to the complete spelling for structured output.
    fn from(snippet: &DiagnosticSnippet) -> Self {
        snippet.source().to_owned()
    }
}

impl From<&DiagnosticForeignText> for String {
    fn from(text: &DiagnosticForeignText) -> Self {
        text.as_str().to_owned()
    }
}

fn bounded_snippet(source: &str) -> String {
    let mut characters = source.char_indices().enumerate().peekable();

    while let Some((ordinal, (offset, character))) = characters.next() {
        if matches!(character, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
            || ordinal == SNIPPET_CHARACTERS - 1 && characters.peek().is_some()
        {
            return format!("{}…", source[..offset].trim_end());
        }
    }

    source.to_owned()
}

#[cfg(test)]
mod tests {
    use super::DiagnosticSnippet;

    #[test]
    fn snippets_preserve_short_code_and_bound_unicode_and_line_breaks() {
        for (source, expected) in [
            (String::new(), String::new()),
            ("inspect(&owner)".to_owned(), "inspect(&owner)".to_owned()),
            ("x".repeat(80), "x".repeat(80)),
            ("λ".repeat(81), format!("{}…", "λ".repeat(79))),
            ("func()\r\n{\r\n}".to_owned(), "func()…".to_owned()),
            ("func()\u{2028}{}".to_owned(), "func()…".to_owned()),
            ("\nbody".to_owned(), "…".to_owned()),
        ] {
            let snippet = DiagnosticSnippet::new(&source);

            assert_eq!(snippet.bounded(), expected);
            assert_eq!(snippet.source(), source);
            assert!(snippet.bounded().chars().count() <= 80);
        }
    }
}
