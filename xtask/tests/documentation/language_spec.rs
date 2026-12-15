use std::collections::BTreeSet;

use prose_style::{MarkdownProse, markdown_prose};

use crate::link::{bare_addresses, is_external, link_targets, resolve};
use crate::repository::{Tracked, read, tracked_files};

const SPECIFICATION: &str = "docs/language";

// The specification describes the language, not one implementation of it. Its prose, headings and links must not use
// these terms, as `docs/language/AGENTS.md` requires.

/// Tool names that prose must not use, besides the workspace crate names. Matched exactly.
const IMPLEMENTATION_NAMES: [&str; 2] = ["brayc", "rustc"];

/// Abbreviations for parts of an implementation. Matched as whole words or parts of a compound word, case-sensitive.
const IMPLEMENTATION_ABBREVIATIONS: [&str; 6] = ["HIR", "IDE", "IR", "JIT", "LLVM", "MIR"];

/// Words for an implementation or a part of one. Matched as whole words or parts of a compound word, ignoring case, so
/// `compiler` also covers `compiler-known`, and `checker` covers `type checker`.
const IMPLEMENTATION_WORDS: [&str; 42] = [
    "backend",
    "checker",
    "codegen",
    "compiler",
    "compilers",
    "diagnostic",
    "diagnostics",
    "emit",
    "emits",
    "emitted",
    "emitting",
    "frontend",
    "interpreter",
    "linker",
    "linkers",
    "lowering",
    "monomorphization",
    "monomorphizations",
    "monomorphize",
    "monomorphized",
    "monomorphizes",
    "monomorphizing",
    "optimisation",
    "optimisations",
    "optimise",
    "optimised",
    "optimiser",
    "optimisers",
    "optimises",
    "optimising",
    "optimization",
    "optimizations",
    "optimize",
    "optimized",
    "optimizer",
    "optimizers",
    "optimizes",
    "optimizing",
    "toolchain",
    "toolchains",
    "tooling",
    "vtable",
];

/// Phrases for parts of an implementation. Matched ignoring case, with words separated by spaces, hyphens or line
/// breaks, so `code generation` also covers `code-generation`.
const IMPLEMENTATION_PHRASES: [&str; 14] = [
    "back end",
    "binding generator",
    "build mode",
    "code generation",
    "code generator",
    "debug build",
    "front end",
    "intermediate representation",
    "language server",
    "machine code",
    "object code",
    "object file",
    "release build",
    "symbol table",
];

/// The package that shares the language's name.
const LANGUAGE_PACKAGE: &str = "bray";

#[test]
fn language_specification_exists() {
    let tracked = Tracked::load();

    assert!(tracked.contains(SPECIFICATION), "language specification directory is missing");

    assert!(
        tracked.contains(&format!("{SPECIFICATION}/index.md")),
        "language specification entry point is missing"
    );
}

#[test]
fn specification_links_and_paths_stay_in_the_repository() {
    let tracked = Tracked::load();
    let mut failures = Vec::new();

    for page in specification_pages() {
        let prose = markdown_prose(&read(&page));

        for (line, problem) in path_problems(&page, &prose, &tracked) {
            failures.push(format!("{page}:{}: {problem}", line + 1));
        }
    }

    assert!(failures.is_empty(), "specification links and paths:\n{}", failures.join("\n"));
}

#[test]
fn specification_prose_names_no_implementation() {
    let terms = implementation_terms();
    let mut failures = Vec::new();

    for page in specification_pages() {
        for (line, term) in implementation_mentions(&markdown_prose(&read(&page)), &terms) {
            failures.push(format!("{page}:{}: `{term}` names an implementation", line + 1));
        }
    }

    assert!(failures.is_empty(), "specification prose:\n{}", failures.join("\n"));
}

/// The specification pages, without the guide for writing them.
fn specification_pages() -> Vec<String> {
    tracked_files(&format!("{SPECIFICATION}/*.md"))
        .into_iter()
        .filter(|page| !page.ends_with("/AGENTS.md"))
        .collect()
}

fn implementation_terms() -> BTreeSet<String> {
    let mut terms = IMPLEMENTATION_NAMES.map(str::to_owned).into_iter().collect::<BTreeSet<_>>();

    for manifest in tracked_files("*Cargo.toml") {
        terms.extend(package_name(&read(&manifest)).filter(|name| name != LANGUAGE_PACKAGE));
    }

    terms
}

fn package_name(manifest: &str) -> Option<String> {
    let package = manifest.split("[package]").nth(1)?;
    let section = package.split("\n[").next().unwrap_or(package);

    section.lines().find_map(|line| {
        let value = line.trim().strip_prefix("name")?.trim_start().strip_prefix('=')?.trim();

        Some(value.trim_matches('"').to_owned())
    })
}

/// Returns each link that leaves the repository and each linked or backticked repository path that Git does not track.
fn path_problems(page: &str, prose: &MarkdownProse, tracked: &Tracked) -> Vec<(usize, String)> {
    let mut problems = Vec::new();

    for (line, text) in prose.lines.iter().enumerate() {
        let mut external = BTreeSet::new();

        for target in link_targets(text) {
            if is_external(target) {
                external.insert(target);
            } else if let Some(path) = resolve(page, target)
                && !tracked.contains(&path)
            {
                problems.push((line, format!("link to `{target}` names `{path}`, which Git does not track")));
            }
        }

        external.extend(bare_addresses(text));

        for address in external {
            problems.push((line, format!("`{address}` leaves the repository")));
        }
    }

    for (line, code) in &prose.inline_code {
        let is_repository_path = !code.contains(char::is_whitespace)
            && code
                .split_once('/')
                .is_some_and(|(first, _)| tracked.has_top_level_directory(first));

        if is_repository_path && !tracked.contains(code.trim_end_matches('/')) {
            problems.push((*line, format!("`{code}` names a repository path that Git does not track")));
        }
    }

    problems
}

fn implementation_mentions(prose: &MarkdownProse, names: &BTreeSet<String>) -> Vec<(usize, String)> {
    let mut mentions = Vec::new();

    // The lowercase parts of every word in page order, for phrases across hyphens and line breaks. Punctuation between
    // two words ends a phrase, so it adds an empty part.
    let mut parts = Vec::new();

    for (line, text) in prose.lines.iter().enumerate() {
        let mut word = String::new();

        for character in text.chars().chain([' ']) {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                word.push(character);

                continue;
            }

            if !word.is_empty() {
                word_mentions(line, word.trim_matches('-'), names, &mut mentions, &mut parts);
                word.clear();
            }

            if !character.is_whitespace() {
                parts.push((line, String::new()));
            }
        }
    }

    for phrase in IMPLEMENTATION_PHRASES {
        let words = phrase.split(' ').collect::<Vec<_>>();

        for window in parts.windows(words.len()) {
            if window.iter().zip(&words).all(|((_, part), word)| part == word) {
                mentions.push((window[0].0, phrase.to_owned()));
            }
        }
    }

    mentions.sort();

    mentions
}

fn word_mentions(
    line: usize,
    word: &str,
    names: &BTreeSet<String>,
    mentions: &mut Vec<(usize, String)>,
    parts: &mut Vec<(usize, String)>,
) {
    let word_parts = word.split(['-', '_']).filter(|part| !part.is_empty()).collect::<Vec<_>>();

    if let Some(name) = names
        .iter()
        .find(|name| word == name.as_str() || (!name.contains('-') && word_parts.contains(&name.as_str())))
    {
        mentions.push((line, name.clone()));
    }

    for part in word_parts {
        let term = IMPLEMENTATION_ABBREVIATIONS
            .iter()
            .find(|term| part == **term)
            .or_else(|| IMPLEMENTATION_WORDS.iter().find(|term| part.eq_ignore_ascii_case(term)));

        if let Some(term) = term {
            mentions.push((line, (*term).to_owned()));
        }

        parts.push((line, part.to_ascii_lowercase()));
    }
}

#[cfg(test)]
mod rules {
    use std::collections::BTreeSet;

    use prose_style::markdown_prose;

    use super::{implementation_mentions, package_name, path_problems};
    use crate::repository::Tracked;

    fn tracked() -> Tracked {
        Tracked::from_files([
            "docs/language/index.md",
            "docs/language/types/forms.md",
            "crates/bray-parser/src/lib.rs",
        ])
    }

    fn problems(text: &str) -> usize {
        path_problems("docs/language/types/page.md", &markdown_prose(text), &tracked()).len()
    }

    #[test]
    fn links_must_stay_in_the_repository() {
        assert_eq!(problems("See [forms](forms.md) and [the index](../index.md#top).\n"), 0);
        assert_eq!(problems("See [the reference](https://example.com/reference).\n"), 1);
        assert_eq!(problems("See <https://example.com>.\n"), 1);
        assert_eq!(problems("[reference]: //example.com/page\n"), 1);
        assert_eq!(problems("Visit https://example.com today.\n"), 1);
    }

    #[test]
    fn linked_and_backticked_paths_must_be_tracked() {
        assert_eq!(problems("See [missing](missing.md).\n"), 1);
        assert_eq!(problems("Read `docs/language/index.md` and `crates/bray-parser`.\n"), 0);
        assert_eq!(problems("Read `docs/language/draft.md`.\n"), 1);
        assert_eq!(problems("Write `std/io` or `a / b` in code.\n"), 0);
        assert_eq!(problems("```text\ndocs/language/draft.md\n```\n"), 0);
    }

    #[test]
    fn prose_must_not_name_an_implementation() {
        let names = ["bray-parser", "brayc"].map(str::to_owned).into_iter().collect::<BTreeSet<_>>();

        let mentions = |text: &str| {
            implementation_mentions(&markdown_prose(text), &names)
                .into_iter()
                .map(|(_, term)| term)
                .collect::<Vec<_>>()
        };

        assert_eq!(mentions("Lowering to MIR happens later.\n"), ["MIR", "lowering"]);
        assert_eq!(mentions("The MIR-based check runs in bray-parser.\n"), ["MIR", "bray-parser"]);

        assert_eq!(
            mentions("A Compiler-known optimizer emits it.\n"),
            ["compiler", "emits", "optimizer"]
        );

        assert_eq!(
            mentions("Code-generation and the\nfront end.\n"),
            ["code generation", "front end"]
        );

        for allowed in [
            "Bray-owned values and `MIR` in code are fine. Mirror the bray-parsers.\n",
            "An ir or mir value. Go to the back. End of story.\n",
            "Compile-time checking of compiled interfaces, the runtime, links, symbols and optimistic builds.\n",
        ] {
            assert!(mentions(allowed).is_empty(), "{allowed}");
        }
    }

    #[test]
    fn package_names_come_from_the_package_section() {
        assert_eq!(
            package_name("[workspace]\nname = \"no\"\n\n[package]\nname = \"bray-parser\"\n").as_deref(),
            Some("bray-parser")
        );

        assert_eq!(package_name("[workspace]\nmembers = []\n"), None);
    }
}
