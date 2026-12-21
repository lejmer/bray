//! Checks the words that names contain.

use std::path::Path;

use ra_ap_syntax::ast::{HasName, HasVisibility};
use ra_ap_syntax::{AstNode, SyntaxNode, TextRange, ast};

use super::diagnostic::{Diagnostic, Rule};
use super::policy::{ReservedWord, is_within};
use super::source::range_is_test_only;

/// Reports the names of items, fields and variants that contain a word reserved for other code.
pub(super) fn check_reserved_words(
    path: &Path,
    file: &ast::SourceFile,
    test_ranges: &[TextRange],
    words: &[ReservedWord<'_>],
) -> Vec<Diagnostic> {
    let words = words
        .iter()
        .filter(|word| !is_within(path, word.directories))
        .collect::<Vec<_>>();

    if words.is_empty() {
        return Vec::new();
    }

    let mut diagnostics = Vec::new();

    for node in file.syntax().descendants().filter(is_declaration) {
        let Some(name) = ast::AnyHasName::cast(node.clone()).and_then(|named| named.name()) else {
            continue;
        };

        if range_is_test_only(node.text_range(), test_ranges) {
            continue;
        }

        let text = name.text();

        for word in &words {
            if segments(&text).any(|segment| word.forms.iter().any(|form| segment.eq_ignore_ascii_case(form))) {
                diagnostics.push(
                    Diagnostic::new(Rule::ReservedWord, name.syntax().text_range().start())
                        .with_message(format!(
                            "`{text}` uses the word `{}`, which means {}",
                            word.forms[0], word.meaning
                        ))
                        .with_help("name it after what it is")
                        .for_item(node.text_range()),
                );
            }
        }
    }

    diagnostics
}

/// Returns whether a node declares an item, a field or a variant.
pub(super) fn is_declaration(node: &SyntaxNode) -> bool {
    ast::Item::can_cast(node.kind()) || ast::RecordField::can_cast(node.kind()) || ast::Variant::can_cast(node.kind())
}

/// Checks the names of visible items and fields, and of the parameters, variants and members that belong to them.
/// Each abbreviation comes with the word to use instead.
pub(super) fn check_abbreviations(
    file: &ast::SourceFile,
    test_ranges: &[TextRange],
    abbreviations: &[(&str, &str)],
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for node in file.syntax().descendants() {
        if !is_visible(&node) || range_is_test_only(node.text_range(), test_ranges) {
            continue;
        }

        let parameters = ast::Fn::cast(node.clone())
            .and_then(|function| function.param_list())
            .into_iter()
            .flat_map(|list| list.params())
            .filter_map(|parameter| parameter.pat())
            .flat_map(|pattern| pattern.syntax().descendants().filter_map(ast::IdentPat::cast))
            .filter_map(|pattern| pattern.name());

        for name in ast::AnyHasName::cast(node.clone())
            .and_then(|named| named.name())
            .into_iter()
            .chain(parameters)
        {
            let text = name.text();

            let Some((abbreviation, word)) = abbreviations
                .iter()
                .find(|(abbreviation, _)| segments(&text).any(|segment| segment.eq_ignore_ascii_case(abbreviation)))
            else {
                continue;
            };

            diagnostics.push(
                Diagnostic::new(Rule::PublicAbbreviation, name.syntax().text_range().start())
                    .with_message(format!("`{text}` abbreviates `{word}` to `{abbreviation}`"))
                    .with_help(format!("write `{word}` in names that other modules use"))
                    .for_item(node.text_range()),
            );
        }
    }

    diagnostics
}

/// Returns whether other modules can use the name that a node declares, because the node or the enum or trait that it
/// belongs to is visible.
fn is_visible(node: &SyntaxNode) -> bool {
    if ast::AnyHasVisibility::cast(node.clone()).is_some_and(|owner| owner.visibility().is_some()) {
        return true;
    }

    let member_of = |is_owner: fn(ra_ap_syntax::SyntaxKind) -> bool| {
        node.ancestors()
            .skip(1)
            .find(|ancestor| is_owner(ancestor.kind()))
            .is_some_and(|owner| is_visible(&owner))
    };

    if ast::Variant::can_cast(node.kind()) {
        return member_of(ast::Enum::can_cast);
    }

    if ast::RecordField::can_cast(node.kind()) {
        return node
            .ancestors()
            .find_map(ast::Variant::cast)
            .is_some_and(|variant| is_visible(variant.syntax()));
    }

    let is_trait_member = node
        .parent()
        .and_then(|list| list.parent())
        .is_some_and(|owner| ast::Trait::can_cast(owner.kind()));

    is_trait_member && member_of(ast::Trait::can_cast)
}

/// Splits a name at underscores and before the capitals that start a word, as in `raw_src`, `SrcMap` and `IRSymbol`.
fn segments(name: &str) -> impl Iterator<Item = &str> {
    name.split('_').flat_map(|part| {
        let characters = part.char_indices().collect::<Vec<_>>();

        let mut starts = characters
            .windows(2)
            .enumerate()
            .filter(|(index, pair)| {
                let next = characters.get(index + 2);

                pair[1].1.is_uppercase()
                    && (!pair[0].1.is_uppercase() || next.is_some_and(|next| next.1.is_lowercase()))
            })
            .map(|(_, pair)| pair[1].0)
            .collect::<Vec<_>>();

        starts.insert(0, 0);
        starts.push(part.len());

        starts.windows(2).map(|bounds| &part[bounds[0]..bounds[1]]).collect::<Vec<_>>()
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ra_ap_syntax::{Edition, SourceFile};

    use super::{check_abbreviations, check_reserved_words, segments};
    use crate::policy::ReservedWord;
    use crate::source::test_only_ranges;

    fn count(source: &str) -> usize {
        let file = SourceFile::parse(source, Edition::Edition2024).tree();
        let abbreviations = [("idx", "index"), ("src", "source")];

        check_abbreviations(&file, &test_only_ranges(&file, source), &abbreviations).len()
    }

    #[test]
    fn names_split_into_words() {
        for (name, expected) in [
            ("raw_src_text", vec!["raw", "src", "text"]),
            ("SrcMap", vec!["Src", "Map"]),
            ("IRSymbol", vec!["IR", "Symbol"]),
            ("MAX_IDX", vec!["MAX", "IDX"]),
            ("source", vec!["source"]),
        ] {
            assert_eq!(segments(name).collect::<Vec<_>>(), expected, "{name}");
        }
    }

    #[test]
    fn abbreviations_in_visible_names_are_reported() {
        for source in [
            "pub fn read_src() {}",
            "pub(crate) fn read(src: &str) {}",
            "pub fn read((first, idx): (u8, usize)) {}",
            "pub struct SrcMap;",
            "struct Map { pub src: u8 }",
            "struct Map(u8); impl Map { pub fn idx(&self) {} }",
            "pub enum Kind { Idx }",
            "pub enum Kind { Name { src: u8 } }",
            "pub trait Read { fn read(&self, src: u8); }",
            "pub const MAX_IDX: usize = 0;",
        ] {
            assert_eq!(count(source), 1, "{source}");
        }
    }

    #[test]
    fn private_names_tests_and_whole_words_are_accepted() {
        for source in [
            "fn read(src: &str) { let idx = 0; }",
            "struct Map { src: u8 }",
            "enum Kind { Idx { src: u8 } }",
            "trait Read { fn read(&self, src: u8); }",
            "pub fn read(source: &str) { let src = source; }",
            "pub fn srcset() {}",
            "#[cfg(test)]\nmod tests { pub fn src() {} }",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
    }

    #[test]
    fn reserved_words_belong_to_their_directories() {
        let count = |path: &str, source: &str| {
            let file = SourceFile::parse(source, Edition::Edition2024).tree();

            let words = [ReservedWord {
                forms: ["proof", "proofs"],
                meaning: "a checked argument",
                directories: &["crates/checker"],
            }];

            check_reserved_words(Path::new(path), &file, &test_only_ranges(&file, source), &words).len()
        };

        for source in [
            "struct ProofStore;",
            "fn read_proofs() {}",
            "struct Store { proof: u8 }",
            "enum Kind { Proof }",
            "mod proof;",
        ] {
            assert_eq!(count("crates/other/src/lib.rs", source), 1, "{source}");
            assert_eq!(count("crates/checker/src/lib.rs", source), 0, "{source}");
        }

        for source in [
            "fn proofread() {}",
            "fn read() { let proof = 0; }",
            "use checker::Proof;",
            "#[cfg(test)]\nmod tests { fn proof() {} }",
        ] {
            assert_eq!(count("crates/other/src/lib.rs", source), 0, "{source}");
        }
    }
}
