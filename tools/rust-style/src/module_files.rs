//! Checks how module files are placed: siblings that share a prefix, and test modules in their own file.

use std::path::{Path, PathBuf};

use ra_ap_syntax::ast::{HasAttrs, HasModuleItem, HasName};
use ra_ap_syntax::{AstNode, AstToken, Edition, SourceFile, TextSize, ast};

use super::diagnostic::{Diagnostic, Rule};
use super::source::{self, is_test_only, line_starts};

/// The lines that the tests of a module need before they can live in their own file.
const SEPARATE_TEST_LINES: usize = 1000;

/// Reports `foo_bar.rs` beside `foo.rs` or `foo/`. Files that Cargo compiles as their own target and files beside a
/// manifest, such as a build script, aren't modules.
pub(super) fn check_sibling_prefix(path: &Path) -> Option<Diagnostic> {
    let directory = path.parent()?;
    let stem = path.file_stem()?.to_str()?;

    if directory.join("Cargo.toml").is_file() || is_target_directory(directory) {
        return None;
    }

    let (parent, child) = stem
        .match_indices('_')
        .map(|(index, _)| (&stem[..index], &stem[index + 1..]))
        .find(|(parent, _)| {
            !parent.is_empty() && (directory.join(format!("{parent}.rs")).is_file() || directory.join(parent).is_dir())
        })?;

    Some(
        Diagnostic::new(Rule::SiblingModulePrefix, TextSize::new(0))
            .with_message(format!("module file `{stem}.rs` is named after its sibling `{parent}`"))
            .with_help(format!("move it to `{parent}/{child}.rs`"))
            .for_file(),
    )
}

fn is_target_directory(directory: &Path) -> bool {
    let is_target_name = directory
        .file_name()
        .is_some_and(|name| ["benches", "bin", "examples", "tests"].iter().any(|target| name == *target));

    is_target_name
        && directory
            .ancestors()
            .skip(1)
            .take(2)
            .any(|ancestor| ancestor.join("Cargo.toml").is_file())
}

/// Reports test modules that are stored in their own file although they're short.
pub(super) fn check_separate_tests(
    path: &Path,
    source: &str,
    file: &ast::SourceFile,
) -> Result<Vec<Diagnostic>, String> {
    let mut diagnostics = Vec::new();

    for module in external_test_modules(source, file) {
        let Some(child) = module_path(path, &module) else {
            continue;
        };

        let mut files = vec![child.clone()];
        let submodules = child.with_extension("");

        if submodules.is_dir() {
            files.extend(source::rust_source_paths(&submodules)?);
        }

        let mut lines = 0;
        let mut has_tests = false;

        for file in files {
            let source = std::fs::read_to_string(&file).map_err(|error| source::io_error("read", &file, error))?;

            lines += line_starts(&source).len();
            has_tests |= contains_test(&source);
        }

        if !has_tests || lines > SEPARATE_TEST_LINES {
            continue;
        }

        let range = module.syntax().text_range();

        diagnostics.push(
            Diagnostic::new(Rule::SeparateTestModule, range.start())
                .with_message(format!(
                    "test module has {lines} lines; a separate file needs more than {SEPARATE_TEST_LINES}"
                ))
                .with_help("write the tests in an inline module of the file that they test")
                .for_item(range),
        );
    }

    Ok(diagnostics)
}

/// Returns the files that exist only for tests, because a `#[cfg(test)]` module of another file declares them.
pub(super) fn test_only_files(path: &Path, source: &str, file: &ast::SourceFile) -> Vec<PathBuf> {
    external_test_modules(source, file)
        .filter_map(|module| module_path(path, &module))
        .collect()
}

fn external_test_modules(source: &str, file: &ast::SourceFile) -> impl Iterator<Item = ast::Module> {
    file.items().filter_map(move |item| match item {
        ast::Item::Module(module) if module.semicolon_token().is_some() && is_test_only(&module, source) => {
            Some(module)
        }
        _ => None,
    })
}

/// Returns the existing file of a module that `parent` declares.
fn module_path(parent: &Path, module: &ast::Module) -> Option<PathBuf> {
    let directory = parent.parent()?;

    let path = module.attrs().find_map(|attribute| {
        let ast::Meta::KeyValueMeta(meta) = attribute.meta()? else {
            return None;
        };

        let value = meta.expr()?.syntax().descendants_with_tokens().find_map(|element| {
            ast::String::cast(element.into_token()?).and_then(|text| text.value().ok().map(|text| text.into_owned()))
        })?;

        (meta.path()?.syntax().text() == "path").then_some(value)
    });

    let candidate = match path {
        Some(path) => directory.join(path),
        None => {
            let stem = parent.file_stem()?;

            let directory = if ["lib", "main", "mod"].iter().any(|root| stem == *root) {
                directory.to_owned()
            } else {
                directory.join(stem)
            };

            directory.join(format!("{}.rs", module.name()?.text()))
        }
    };

    candidate.is_file().then_some(candidate)
}

fn contains_test(source: &str) -> bool {
    SourceFile::parse(source, Edition::Edition2024)
        .tree()
        .syntax()
        .descendants()
        .filter_map(ast::Fn::cast)
        .flat_map(|function| function.attrs())
        .any(|attribute| attribute.syntax().text() == "#[test]")
}
