use bray_source::{LineIndex, TextSize};

/// A rule of the style guide. A file can state an exemption from it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Rule {
    DeclarationName,
    FileName,
    FileTooLarge,
    ImportOrder,
    ModuleRoot,
}

impl Rule {
    pub(super) const ALL: [Self; 5] = [
        Self::DeclarationName,
        Self::FileName,
        Self::FileTooLarge,
        Self::ImportOrder,
        Self::ModuleRoot,
    ];

    pub(super) const fn identifier(self) -> &'static str {
        match self {
            Self::DeclarationName => "declaration-name",
            Self::FileName => "file-name",
            Self::FileTooLarge => "file-too-large",
            Self::ImportOrder => "import-order",
            Self::ModuleRoot => "module-root",
        }
    }
}

#[derive(Debug)]
pub(super) struct Violation {
    pub(super) rule: Rule,
    /// Where the violation starts, unless it concerns the whole file.
    pub(super) offset: Option<TextSize>,
    pub(super) message: String,
}

/// Writes a failure with the position that an editor can open.
pub(super) fn describe(path: &str, text: &str, violation: &Violation) -> String {
    let position = violation.offset.and_then(|offset| {
        LineIndex::new(text)
            .expect("a parsed source fits compact offsets")
            .line_column(offset)
    });

    let position = position.map_or_else(String::new, |start| format!(":{}:{}", start.line(), start.column()));

    format!("{path}{position}: {} ({})", violation.message, violation.rule.identifier())
}
