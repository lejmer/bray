use std::collections::BTreeSet;
use std::path::Path;

use prose_style::check_markdown_prose;

use super::guard::forbidden_profile_term;
use super::{argument, forbidden_internal_term};

const OTHER_USER_FACING_CATALOG_SOURCES: &[(&str, &str)] = &[
    ("build_progress.rs", include_str!("build_progress.rs")),
    ("diagnostics.rs", include_str!("diagnostics.rs")),
    ("interface.rs", include_str!("interface.rs")),
    ("label.rs", include_str!("label.rs")),
    ("language_server.rs", include_str!("language_server.rs")),
    ("metric.rs", include_str!("metric.rs")),
    ("related.rs", include_str!("related.rs")),
    ("suggestion.rs", include_str!("suggestion.rs")),
    ("test_report.rs", include_str!("test_report.rs")),
    ("run_report.rs", include_str!("run_report.rs")),
    ("storage_report.rs", include_str!("storage_report.rs")),
    ("../command_help.rs", include_str!("../../command_help.rs")),
];

const PROFILE_SOURCE: (&str, &str) = ("profile.rs", include_str!("profile.rs"));

#[test]
fn ordinary_user_messages_do_not_expose_compiler_implementation_terms() {
    for &(catalog, source) in argument::USER_FACING_SOURCES.iter().chain(OTHER_USER_FACING_CATALOG_SOURCES) {
        for literal in rust_string_literals(source) {
            if let Some(forbidden) = forbidden_internal_term(&literal) {
                panic!("{catalog} user message exposes internal term {forbidden:?}: {literal:?}");
            }
        }
    }

    for literal in rust_string_literals(PROFILE_SOURCE.1) {
        if let Some(forbidden) = forbidden_profile_term(&literal) {
            panic!(
                "{} user message exposes internal term {forbidden:?}: {literal:?}",
                PROFILE_SOURCE.0
            );
        }
    }
}

// The inventory test below proves that these sources hold every English message text and phrase.
#[test]
fn user_messages_follow_the_prose_rules() {
    let sources = argument::USER_FACING_SOURCES
        .iter()
        .chain(OTHER_USER_FACING_CATALOG_SOURCES)
        .chain([&PROFILE_SOURCE]);

    let failures = sources
        .flat_map(|&(catalog, source)| {
            rust_string_literals(&production_code(source))
                .into_iter()
                .filter_map(move |literal| {
                    let finding = check_markdown_prose(&literal).into_iter().next()?;

                    Some(format!("{catalog}: {}: {literal:?}", finding.violation))
                })
        })
        .collect::<Vec<_>>();

    assert!(
        failures.is_empty(),
        "user messages break the prose rules:\n{}",
        failures.join("\n")
    );
}

#[test]
fn english_source_inventory_covers_every_renderer_leaf() {
    let english_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/catalog/english");
    let mut actual = BTreeSet::new();

    collect_rust_sources(&english_root, &english_root, &mut actual);
    actual.remove("argument/catalog.rs");
    actual.remove("argument/tests.rs");
    actual.remove("guard.rs");
    actual.remove("tests.rs");

    let mut declared = argument::USER_FACING_SOURCES
        .iter()
        .map(|(path, _)| (*path).to_owned())
        .collect::<BTreeSet<_>>();

    declared.extend(
        OTHER_USER_FACING_CATALOG_SOURCES
            .iter()
            .map(|(path, _)| *path)
            .filter(|path| !path.starts_with("../"))
            .map(str::to_owned),
    );

    declared.insert(PROFILE_SOURCE.0.to_owned());

    assert_eq!(declared, actual);

    let candidate_source = argument::USER_FACING_SOURCES
        .iter()
        .find_map(|(path, source)| (*path == "argument/selection/candidate.rs").then_some(*source))
        .expect("selection candidate renderer must be inventoried");

    assert!(rust_string_literals(candidate_source).contains(&"no candidates".to_owned()));
}

fn collect_rust_sources(directory: &Path, root: &Path, sources: &mut BTreeSet<String>) {
    let mut entries = std::fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", directory.display()))
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|error| panic!("failed to inspect {}: {error}", directory.display()));

    entries.sort_by_key(std::fs::DirEntry::path);

    for entry in entries {
        let path = entry.path();

        if path.is_dir() {
            collect_rust_sources(&path, root, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.insert(relative_source_path(&path, root));
        }
    }
}

fn relative_source_path(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or_else(|error| panic!("{} is not beneath {}: {error}", path.display(), root.display()))
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Returns the source before its unit test module, whose literals are test input rather than messages.
fn production_code(source: &str) -> String {
    let source = source.replace("\r\n", "\n");

    match source.find("#[cfg(test)]\nmod tests") {
        Some(end) => source[..end].to_owned(),
        None => source,
    }
}

fn rust_string_literals(source: &str) -> Vec<String> {
    let mut literals = Vec::new();
    let mut current = String::new();
    let mut in_string = false;
    let mut escaped = false;

    for character in source.chars() {
        if !in_string {
            if character == '"' {
                in_string = true;
            }

            continue;
        }

        if escaped {
            current.push(character);
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            literals.push(std::mem::take(&mut current));
            in_string = false;
        } else {
            current.push(character);
        }
    }

    literals
}
