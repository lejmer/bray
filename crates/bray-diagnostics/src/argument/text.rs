use std::borrow::Cow;
use std::fmt::{self, Display, Formatter};

use bray_source::{SourceSnapshot, TextRange};
use bray_syntax::SyntaxKind;

/// Maximum number of characters in a source snippet, including the omission marker.
const SNIPPET_CHARACTERS: usize = 80;

/// Marks text that a bounded snippet leaves out.
const OMISSION: &str = "...";

/// A typed domain value whose spelling is a name a diagnostic can show.
///
/// Implement it in the crate that owns a name or identity type, where that type's own
/// construction rules decide what a valid name is. Untyped text such as `str` or `String` is
/// never a name source.
pub trait DiagnosticNameSource {
    /// Returns the exact name spelling.
    fn diagnostic_name(&self) -> Cow<'_, str>;
}

/// Runtime artifacts are named by their canonical artifact identity.
///
/// The identity type lives in the dependency-free runtime model, so its name source lives here.
impl DiagnosticNameSource for bray_runtime_model::RuntimeArtifactId {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

/// Native binary symbols are named by their exact symbol spelling.
///
/// The symbol type lives in the dependency-free runtime model, so its name source lives here.
impl DiagnosticNameSource for bray_runtime_model::BinarySymbolName {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

/// Fails to compile when untyped text becomes a name source.
///
/// Only this crate can implement the trait for these foreign types. Each probe resolves to the
/// blanket implementation alone. A `DiagnosticNameSource` implementation for the probed type
/// adds a second candidate and makes the probe ambiguous.
const _: () = {
    trait NotNameSource<Marker> {
        const PROBE: () = ();
    }

    impl<T: ?Sized> NotNameSource<()> for T {}

    struct Implements;

    impl<T: ?Sized + DiagnosticNameSource> NotNameSource<Implements> for T {}

    let () = <str as NotNameSource<_>>::PROBE;

    let () = <String as NotNameSource<_>>::PROBE;

    let () = <Box<str> as NotNameSource<_>>::PROBE;

    let () = <std::sync::Arc<str> as NotNameSource<_>>::PROBE;

    let () = <std::rc::Rc<str> as NotNameSource<_>>::PROBE;

    let () = <Cow<'static, str> as NotNameSource<_>>::PROBE;
};

impl<T: DiagnosticNameSource + ?Sized> DiagnosticNameSource for &T {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        (**self).diagnostic_name()
    }
}

/// A typed origin of text that a diagnostic quotes as a spelling.
///
/// Implement it on the boundary type that brings text into the compiler, such as a source range,
/// a command-line argument, or a decoded document value. Every typed name source is also a
/// snippet source. Untyped text such as `str` or `String` never is.
pub trait DiagnosticSnippetSource {
    /// Returns the exact spelling.
    fn diagnostic_snippet(&self) -> Cow<'_, str>;
}

impl<T: DiagnosticNameSource + ?Sized> DiagnosticSnippetSource for T {
    fn diagnostic_snippet(&self) -> Cow<'_, str> {
        self.diagnostic_name()
    }
}

/// Filesystem paths are quoted by their displayed spelling.
impl DiagnosticSnippetSource for std::path::Path {
    fn diagnostic_snippet(&self) -> Cow<'_, str> {
        self.to_string_lossy()
    }
}

/// Fails to compile when untyped text becomes a snippet source.
///
/// The probes work like the name-source probes above.
const _: () = {
    trait NotSnippetSource<Marker> {
        const PROBE: () = ();
    }

    impl<T: ?Sized> NotSnippetSource<()> for T {}

    struct Implements;

    impl<T: ?Sized + DiagnosticSnippetSource> NotSnippetSource<Implements> for T {}

    let () = <str as NotSnippetSource<_>>::PROBE;

    let () = <String as NotSnippetSource<_>>::PROBE;

    let () = <Box<str> as NotSnippetSource<_>>::PROBE;

    let () = <std::sync::Arc<str> as NotSnippetSource<_>>::PROBE;

    let () = <std::rc::Rc<str> as NotSnippetSource<_>>::PROBE;

    let () = <Cow<'static, str> as NotSnippetSource<_>>::PROBE;
};

/// A typed origin of a report that an external tool, library, or the host produced.
///
/// Every error type is a foreign-text source through its `Display` report. Implement it on the
/// type that carries a report across a boundary, such as a backend library report.
pub trait DiagnosticForeignSource {
    /// Returns the exact report.
    fn diagnostic_report(&self) -> Cow<'_, str>;
}

impl<T: std::error::Error + ?Sized> DiagnosticForeignSource for T {
    fn diagnostic_report(&self) -> Cow<'_, str> {
        Cow::Owned(self.to_string())
    }
}

/// Fails to compile when untyped text becomes a foreign-text source.
///
/// The probes work like the name-source probes above.
const _: () = {
    trait NotForeignSource<Marker> {
        const PROBE: () = ();
    }

    impl<T: ?Sized> NotForeignSource<()> for T {}

    struct Implements;

    impl<T: ?Sized + DiagnosticForeignSource> NotForeignSource<Implements> for T {}

    let () = <str as NotForeignSource<_>>::PROBE;

    let () = <String as NotForeignSource<_>>::PROBE;

    let () = <Box<str> as NotForeignSource<_>>::PROBE;

    let () = <std::sync::Arc<str> as NotForeignSource<_>>::PROBE;

    let () = <std::rc::Rc<str> as NotForeignSource<_>>::PROBE;

    let () = <Cow<'static, str> as NotForeignSource<_>>::PROBE;
};

/// A source name or project identity that a diagnostic names.
///
/// Names identify declarations, members, packages, products, targets, tools, and similar
/// constructs. They come from typed domain values through [`DiagnosticNameSource`]. Text a
/// user wrote that did not resolve belongs in a [`DiagnosticSnippet`].
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticName(Box<str>);

impl DiagnosticName {
    /// Creates the name of a typed domain value.
    pub fn of(source: &(impl DiagnosticNameSource + ?Sized)) -> Self {
        Self(source.diagnostic_name().into())
    }

    /// Creates the source spelling of a fixed keyword, such as `self`.
    ///
    /// # Panics
    ///
    /// Panics when `kind` has no fixed source spelling.
    pub fn keyword(kind: SyntaxKind) -> Self {
        Self(
            kind.fixed_text()
                .unwrap_or_else(|| panic!("{kind:?} has no fixed source spelling"))
                .into(),
        )
    }

    /// Creates a name from test fixture text.
    #[cfg(test)]
    pub(crate) fn new(name: &str) -> Self {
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
/// characters, ends before the first line break, and marks omitted text with `...`. Messages
/// embed only the bounded form. Structured output such as JSON keeps the complete source.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticSnippet {
    bounded: Box<str>,
    source: Box<str>,
}

impl DiagnosticSnippet {
    /// Creates a snippet of `source` and its bounded message form.
    pub(crate) fn new(source: &str) -> Self {
        Self {
            bounded: bounded_snippet(source).into(),
            source: source.into(),
        }
    }

    /// Creates a snippet of the spelling a typed origin holds.
    pub fn of(source: &(impl DiagnosticSnippetSource + ?Sized)) -> Self {
        Self::new(&source.diagnostic_snippet())
    }

    /// Creates a snippet of the Bray source text that `range` covers in `snapshot`.
    ///
    /// # Panics
    ///
    /// Panics when `range` does not lie on character boundaries of `snapshot`. Syntax ranges
    /// always do.
    pub fn from_source(snapshot: &SourceSnapshot, range: TextRange) -> Self {
        let text = snapshot.text_slice(range).unwrap_or_else(|| {
            panic!(
                "source range {range:?} must lie on character boundaries of {:?}",
                snapshot.source_id()
            )
        });

        Self::new(text)
    }

    /// Returns the bounded form that messages embed.
    pub fn bounded(&self) -> &str {
        &self.bounded
    }

    /// Returns the complete spelling for structured output such as JSON.
    ///
    /// Messages embed only the bounded form.
    pub fn structured_output_source(&self) -> &str {
        &self.source
    }
}

/// Text reported by an external tool or library.
///
/// Renderers present foreign text as quoted tool output, never as message prose.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticForeignText(Box<str>);

impl DiagnosticForeignText {
    /// Creates foreign text from a report this crate captured from an external tool.
    pub(crate) fn new(text: &str) -> Self {
        Self(text.into())
    }

    /// Creates foreign text from the report a typed origin carries.
    pub fn of(source: &(impl DiagnosticForeignSource + ?Sized)) -> Self {
        Self(source.diagnostic_report().into())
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
        self.structured_output_source() == other
    }
}

impl PartialEq<&str> for DiagnosticSnippet {
    fn eq(&self, other: &&str) -> bool {
        self.structured_output_source() == *other
    }
}

impl From<&DiagnosticName> for String {
    fn from(name: &DiagnosticName) -> Self {
        name.as_str().to_owned()
    }
}

impl From<&DiagnosticForeignText> for String {
    fn from(text: &DiagnosticForeignText) -> Self {
        text.as_str().to_owned()
    }
}

impl Display for DiagnosticSnippet {
    /// Writes the bounded form that messages embed.
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.bounded)
    }
}

/// Returns the bounded form of `text` that the shared snippet formatter produces.
///
/// Renderers use it to bound text they assemble from typed values, such as a condition path.
pub fn bounded_snippet(source: &str) -> String {
    let line_end = source.find(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']);
    let line = &source[..line_end.unwrap_or(source.len())];
    let line_characters = line.chars().count();

    if line_end.is_none() && line_characters <= SNIPPET_CHARACTERS {
        return source.to_owned();
    }

    let kept_characters = SNIPPET_CHARACTERS - OMISSION.len();

    let kept = match line.char_indices().nth(kept_characters) {
        Some((offset, _)) => &line[..offset],
        None => line,
    };

    format!("{}{OMISSION}", kept.trim_end())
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
            ("λ".repeat(81), format!("{}...", "λ".repeat(77))),
            (format!("{}\nbody", "x".repeat(80)), format!("{}...", "x".repeat(77))),
            ("func()\r\n{\r\n}".to_owned(), "func()...".to_owned()),
            ("func()\u{2028}{}".to_owned(), "func()...".to_owned()),
            ("\nbody".to_owned(), "...".to_owned()),
        ] {
            let snippet = DiagnosticSnippet::new(&source);

            assert_eq!(snippet.bounded(), expected);
            assert_eq!(snippet.structured_output_source(), source);
            assert!(snippet.bounded().chars().count() <= 80);
        }
    }
}
