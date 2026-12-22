/// Exact contract violated by an installed bundle of translated messages.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticMessageCatalogProblem {
    /// The bundle manifest uses a format that this toolchain does not read.
    UnsupportedFormat {
        expected: u32,
        actual: u32,
    },
    /// The bundle translates the messages of another toolchain.
    MessageSetMismatch {
        expected: u32,
        actual: u32,
    },
    /// The manifest lists a locale that is not a BCP 47 language tag.
    InvalidLocale(crate::DiagnosticSnippet),
    /// The manifest lists a locale under another spelling than its canonical one.
    NonCanonicalLocale {
        locale: crate::DiagnosticSnippet,
        canonical: crate::DiagnosticName,
    },
    /// The manifest lists a locale more than once, or lists the locale of the built-in messages.
    DuplicateLocale(crate::DiagnosticName),
    /// A catalog does not translate a message of this toolchain.
    MissingMessage(crate::DiagnosticName),
    /// A catalog translates a message that this toolchain does not have.
    UnknownMessage(crate::DiagnosticSnippet),
    /// A catalog translates one message more than once.
    DuplicateMessage(crate::DiagnosticName),
    /// A translation shows nothing.
    EmptyTranslation(crate::DiagnosticName),
    /// A translation leaves out an argument that the message shows.
    MissingArgument {
        message: crate::DiagnosticName,
        argument: crate::DiagnosticArgName,
    },
    /// A translation shows an argument that the message does not have.
    UnknownArgument {
        message: crate::DiagnosticName,
        argument: crate::DiagnosticSnippet,
    },
}
