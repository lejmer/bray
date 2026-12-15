//! The spelling of a Bray identifier, shared by the lexer and every name built from one.

/// Returns whether `character` can start an identifier.
///
/// An identifier starts with an ASCII letter. A leading underscore is not an identifier.
pub const fn is_identifier_start(character: char) -> bool {
    character.is_ascii_alphabetic()
}

/// Returns whether `character` can follow the first character of an identifier.
pub const fn is_identifier_continue(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

/// Returns whether `text` is spelled as an identifier.
///
/// Keyword spellings such as `self` count, because a keyword has the shape of an identifier.
///
/// ```
/// assert!(bray_syntax::is_identifier("value_2"));
/// assert!(!bray_syntax::is_identifier("_value"));
/// assert!(!bray_syntax::is_identifier("two words"));
/// ```
pub fn is_identifier(text: &str) -> bool {
    let mut characters = text.chars();

    characters.next().is_some_and(is_identifier_start) && characters.all(is_identifier_continue)
}

#[cfg(test)]
mod tests {
    use super::is_identifier;

    #[test]
    fn identifiers_are_ascii_words_that_start_with_a_letter() {
        for valid in ["a", "Value", "value_2", "self", "x_"] {
            assert!(is_identifier(valid), "{valid:?}");
        }

        for invalid in [
            "",
            "_",
            "_value",
            "2value",
            "two words",
            "line\nbreak",
            "bell\u{7}",
            "tick`",
            "caf\u{e9}",
            "a-b",
            "a.b",
        ] {
            assert!(!is_identifier(invalid), "{invalid:?}");
        }
    }
}
