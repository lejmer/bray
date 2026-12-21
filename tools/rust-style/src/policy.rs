//! Rules that depend on how the checked workspace is organized, which its owner states.

use std::path::Path;

/// What a workspace decides for itself. All paths are relative to its root.
pub struct Policy<'a> {
    /// Abbreviations that names other modules use must not contain, each with the word to use instead.
    pub abbreviations: &'a [(&'a str, &'a str)],
    /// Words that have one meaning, so that only the code that they describe may use them in its names.
    pub reserved_words: &'a [ReservedWord<'a>],
    /// The directories of the crates that border native code. Only they can contain unsafe code.
    pub unsafe_directories: &'a [&'a str],
}

/// A word that names one concept of the workspace.
pub struct ReservedWord<'a> {
    /// The singular and the plural of the word.
    pub forms: [&'a str; 2],
    /// What the word means.
    pub meaning: &'a str,
    /// The directories whose code can use the word in its names.
    pub directories: &'a [&'a str],
}

/// Returns whether a file is in one of the directories.
pub(super) fn is_within(path: &Path, directories: &[&str]) -> bool {
    directories.iter().any(|directory| path.starts_with(directory))
}
