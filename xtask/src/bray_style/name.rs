//! The spelling rules for declaration and file names.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Case {
    Pascal,
    Snake,
    Screaming,
}

impl Case {
    pub(super) fn accepts(self, name: &str) -> bool {
        match self {
            Self::Pascal => {
                name.starts_with(|first: char| first.is_ascii_uppercase())
                    && name.chars().all(|character| character.is_ascii_alphanumeric())
                    && !has_spelled_initialism(name)
            }
            // A leading underscore marks a name that isn't used, and `_` alone discards a value.
            Self::Snake => is_words(name.strip_prefix('_').unwrap_or(name), |character| {
                character.is_ascii_lowercase()
            }),
            Self::Screaming => is_words(name, |character| character.is_ascii_uppercase()),
        }
    }

    pub(super) const fn description(self) -> &'static str {
        match self {
            Self::Pascal => "PascalCase, with initialisms written as words",
            Self::Snake => "snake_case",
            Self::Screaming => "SCREAMING_SNAKE_CASE",
        }
    }
}

fn is_words(name: &str, is_letter: impl Fn(char) -> bool) -> bool {
    name.is_empty()
        || name.starts_with(&is_letter)
            && name.split('_').all(|word| {
                !word.is_empty() && word.chars().all(|character| is_letter(character) || character.is_ascii_digit())
            })
}

/// Whether a PascalCase name spells an initialism in capitals, such as `IOError` or `ParseIO`.
///
/// Two capitals before a lowercase letter are a word of one letter and the next word, as in `PThread`.
fn has_spelled_initialism(name: &str) -> bool {
    let characters = name.chars().collect::<Vec<_>>();

    characters
        .chunk_by(|left, right| left.is_ascii_uppercase() == right.is_ascii_uppercase())
        .scan(0, |end, run| {
            *end += run.len();

            Some((run, characters.get(*end)))
        })
        .any(|(run, next)| {
            run[0].is_ascii_uppercase()
                && (run.len() > 2 || run.len() == 2 && !next.is_some_and(|next| next.is_ascii_lowercase()))
        })
}

/// Returns the prefix of a name that only tells the role or visibility of its declaration.
pub(super) fn role_prefix(name: &str) -> Option<&'static str> {
    ["support_", "helper_", "internal_", "external_", "compiler_"]
        .into_iter()
        .find(|prefix| name.starts_with(prefix))
}

/// Returns why a file name without its extension breaks the rules.
pub(super) fn file_name_problem(stem: &str) -> Option<String> {
    if !Case::Snake.accepts(stem) {
        return Some(format!("the file name `{stem}` must use snake_case"));
    }

    let is_vague = ["_impl", "_types", "_functions"].iter().any(|suffix| stem.ends_with(suffix))
        || matches!(stem, "common" | "helpers" | "misc" | "util");

    if is_vague {
        return Some(format!("the file name `{stem}` doesn't tell which concept the file holds"));
    }

    let digits = stem.trim_start_matches(|character: char| !character.is_ascii_digit());
    let number = digits.rsplit('_').next().and_then(|digits| digits.parse::<u32>().ok());

    // A multiple of eight is a width in bits, such as in `complex_64`.
    number
        .filter(|number| number % 8 != 0 || *number == 0)
        .map(|_| format!("the file name `{stem}` must not number the file"))
}

#[cfg(test)]
mod tests {
    use super::{Case, file_name_problem};

    #[test]
    fn cases_accept_their_own_spelling_only() {
        for (case, accepted, rejected) in [
            (
                Case::Pascal,
                &["T", "IoError", "Utf8Text", "PThread", "Complex64"][..],
                &["ioError", "IOError", "UTF8Text", "ParseIO", "Io_Error"][..],
            ),
            (
                Case::Snake,
                &["_", "_unused", "raw_code", "utf8_text", "x"],
                &["rawCode", "Raw", "raw__code", "raw_", "8bit"],
            ),
            (Case::Screaming, &["N", "LIMIT_8"], &["Limit", "limit", "LIMIT_"]),
        ] {
            for name in accepted {
                assert!(case.accepts(name), "{case:?} accepts {name}");
            }

            for name in rejected {
                assert!(!case.accepts(name), "{case:?} rejects {name}");
            }
        }
    }

    #[test]
    fn file_names_say_what_the_file_holds() {
        for stem in ["buffer", "complex_64", "wide_string_utf16"] {
            assert_eq!(file_name_problem(stem), None, "{stem}");
        }

        for stem in [
            "Buffer",
            "raw-buffer",
            "buffer_impl",
            "common",
            "buffer_2",
            "part1",
        ] {
            assert!(file_name_problem(stem).is_some(), "{stem}");
        }
    }
}
