use std::collections::BTreeSet;

use prose_style::{MarkdownProse, markdown_prose};

use crate::repository::{Tracked, read, tracked_files};

const SPECIFICATION: &str = "docs/language";

/// Implementation names that specification prose must not use, besides the workspace crate names. The specification
/// describes the language, not one implementation of it.
const IMPLEMENTATION_TERMS: [&str; 5] = ["brayc", "HIR", "LLVM", "MIR", "rustc"];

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
    let mut terms = IMPLEMENTATION_TERMS.map(str::to_owned).into_iter().collect::<BTreeSet<_>>();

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
            && code.split_once('/').is_some_and(|(first, _)| tracked.has_top_level_directory(first));

        if is_repository_path && !tracked.contains(code.trim_end_matches('/')) {
            problems.push((*line, format!("`{code}` names a repository path that Git does not track")));
        }
    }

    problems
}

/// Returns the targets of inline links, autolinks and link reference definitions on a prose line.
fn link_targets(line: &str) -> Vec<&str> {
    let mut targets = Vec::new();

    let trimmed = line.trim_start();

    if trimmed.starts_with('[')
        && let Some((_, target)) = trimmed.split_once("]: ")
    {
        targets.extend(target.split_whitespace().next());
    }

    let mut rest = line;

    while let Some(start) = rest.find("](") {
        let target = &rest[start + 2..];
        let end = target.find([')', ' ']).unwrap_or(target.len());

        targets.push(target[..end].trim_matches(['<', '>']));
        rest = &target[end..];
    }

    let mut rest = line;

    while let Some(start) = rest.find('<') {
        let target = &rest[start + 1..];
        let end = target.find('>').unwrap_or(target.len());

        if is_external(&target[..end]) {
            targets.push(&target[..end]);
        }

        rest = &target[end..];
    }

    targets
}

/// Returns the addresses written as plain text, such as `https://example.com` outside a link.
fn bare_addresses(line: &str) -> Vec<&str> {
    let mut addresses = Vec::new();
    let mut rest = line;

    while let Some(separator) = rest.find("://") {
        let start = rest[..separator]
            .rfind(|character: char| !(character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')))
            .map_or(0, |index| index + 1);
        let end = separator + rest[separator..].find([' ', ')', '>', '<']).unwrap_or(rest.len() - separator);

        addresses.push(rest[start..end].trim_end_matches(['.', ',', ':']));
        rest = &rest[end..];
    }

    addresses
}

fn is_external(target: &str) -> bool {
    let scheme = target.split_once(':').map(|(scheme, _)| scheme);

    target.starts_with("//")
        || scheme.is_some_and(|scheme| {
            scheme.starts_with(|character: char| character.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.'))
        })
}

/// Resolves a repository link target against the page that contains it. A target that is only a fragment names the page
/// itself and needs no resolution.
fn resolve(page: &str, target: &str) -> Option<String> {
    let path = target.split(['#', '?']).next().unwrap_or_default();

    if path.is_empty() {
        return None;
    }

    let mut components = if path.starts_with('/') {
        Vec::new()
    } else {
        page.split('/').collect::<Vec<_>>()[..page.split('/').count() - 1].to_vec()
    };

    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            component => components.push(component),
        }
    }

    Some(components.join("/"))
}

fn implementation_mentions(prose: &MarkdownProse, terms: &BTreeSet<String>) -> Vec<(usize, String)> {
    let mut mentions = Vec::new();

    for (line, text) in prose.lines.iter().enumerate() {
        for word in text.split(|character: char| !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))) {
            let word = word.trim_matches('-');

            if let Some(term) = terms
                .iter()
                .find(|term| word == term.as_str() || (!term.contains('-') && word.split('-').any(|part| part == term.as_str())))
            {
                mentions.push((line, term.clone()));
            }
        }
    }

    mentions
}

#[cfg(test)]
mod rules {
    use std::collections::BTreeSet;

    use prose_style::markdown_prose;

    use super::{implementation_mentions, package_name, path_problems, resolve};
    use crate::repository::Tracked;

    fn tracked() -> Tracked {
        Tracked::from_files(["docs/language/index.md", "docs/language/types/forms.md", "crates/bray-parser/src/lib.rs"])
    }

    fn problems(text: &str) -> usize {
        path_problems("docs/language/types/page.md", &markdown_prose(text), &tracked()).len()
    }

    #[test]
    fn links_resolve_against_their_page() {
        assert_eq!(resolve("docs/language/types/page.md", "../index.md#scope").as_deref(), Some("docs/language/index.md"));
        assert_eq!(resolve("docs/language/types/page.md", "/crates/x.rs").as_deref(), Some("crates/x.rs"));
        assert_eq!(resolve("docs/language/types/page.md", "#scope"), None);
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
        let terms = ["bray-parser", "MIR"].map(str::to_owned).into_iter().collect::<BTreeSet<_>>();

        let mentions = |text: &str| implementation_mentions(&markdown_prose(text), &terms).len();

        assert_eq!(mentions("Lowering to MIR happens later.\n"), 1);
        assert_eq!(mentions("The MIR-based check runs in bray-parser.\n"), 2);
        assert_eq!(mentions("Bray-owned values and `MIR` in code are fine. Mirror the bray-parsers.\n"), 0);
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
