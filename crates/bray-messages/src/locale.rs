use std::borrow::Cow;

use language_tags::{LanguageTag, ValidationError};

/// Language of user-facing messages, identified by its canonical BCP 47 tag.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DiagnosticLocale(Box<str>);

impl DiagnosticLocale {
    /// Returns the locale that `tag` identifies in its canonical form, or `None` when `tag` is not a BCP 47 tag.
    ///
    /// The canonical form has the conventional letter case and replaces deprecated subtags, so `iw-il` becomes
    /// `he-IL`.
    pub fn try_new(tag: &str) -> Option<Self> {
        let tag = match LanguageTag::parse(tag).ok()?.canonicalize() {
            Ok(tag) => tag,
            // Such a tag names no single language.
            Err(ValidationError::MultipleExtendedLanguageSubtags) => return None,
            Err(error) => panic!("canonicalizing a language tag reports only ambiguous tags: {error:?}"),
        };

        Some(Self(tag.into_string().into_boxed_str()))
    }

    /// Returns the canonical BCP 47 tag.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns this tag followed by its less specific forms, in the order of the RFC 4647 lookup.
    pub(crate) fn lookup(&self) -> impl Iterator<Item = &str> {
        std::iter::successors(Some(self.as_str()), |tag| {
            let (shorter, _) = tag.rsplit_once('-')?;

            // A single character introduces the subtags after it, so it has no meaning at the end of a tag.
            match shorter.rsplit_once('-') {
                Some((prefix, last)) if last.len() == 1 => Some(prefix),
                None if shorter.len() == 1 => None,
                _ => Some(shorter),
            }
        })
    }
}

impl bray_diagnostics::DiagnosticNameSource for DiagnosticLocale {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::DiagnosticLocale;

    #[test]
    fn tags_use_their_canonical_letter_case() {
        assert_eq!(canonical("ZH-hant-tw"), "zh-Hant-TW");
    }

    #[test]
    fn deprecated_subtags_use_their_preferred_values() {
        assert_eq!(canonical("iw-IL"), "he-IL");
    }

    #[test]
    fn text_outside_the_bcp_47_grammar_is_not_a_locale() {
        for text in ["", "e", "en_US", "en-", "de DE", "../de", "C.UTF-8"] {
            assert_eq!(DiagnosticLocale::try_new(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_tag_with_several_extended_languages_is_not_a_locale() {
        assert_eq!(DiagnosticLocale::try_new("zh-cmn-yue"), None);
    }

    #[test]
    fn lookup_removes_the_last_subtag_until_the_language_remains() {
        assert_eq!(lookup("zh-Hant-TW"), ["zh-Hant-TW", "zh-Hant", "zh"]);
    }

    #[test]
    fn lookup_removes_a_single_character_with_the_subtag_it_introduces() {
        assert_eq!(lookup("de-CH-x-phonebk"), ["de-CH-x-phonebk", "de-CH", "de"]);
    }

    #[test]
    fn lookup_of_a_private_use_tag_has_no_less_specific_form() {
        assert_eq!(lookup("x-internal"), ["x-internal"]);
    }

    fn canonical(tag: &str) -> String {
        locale(tag).as_str().to_owned()
    }

    fn lookup(tag: &str) -> Vec<String> {
        locale(tag).lookup().map(str::to_owned).collect()
    }

    fn locale(tag: &str) -> DiagnosticLocale {
        DiagnosticLocale::try_new(tag).expect("fixture must be a BCP 47 tag")
    }
}
