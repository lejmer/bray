//! Public workspace-wide style operations.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use ra_ap_syntax::{AstNode, Edition, SourceFile};
use rayon::prelude::{IntoParallelRefIterator, ParallelIterator};

use super::diagnostic::{Diagnostic, Severity};
use super::policy::Policy;
use super::{
    blank_line, comment, exemption, failure, global_state, module_files, names, source, structure, unsafe_code,
};

/// Applies deterministic fixes and then validates every Rust source file under `root`.
///
/// Diagnostics are written to standard error. The operation fails when source discovery or
/// rewriting fails, or when validation produces any error-level diagnostic.
pub fn fix_workspace(root: &Path, policy: &Policy<'_>) -> Result<(), String> {
    let paths = source::rust_source_paths(root)?;
    let fix_count = fix_sources(&paths)?;

    if fix_count > 0 {
        eprintln!("fixed {fix_count} style violation(s)");
    }

    validate_workspace(root, &paths, policy).map(|_| ())
}

/// Validates every Rust source file under `root` without changing it and returns the number of
/// warning-level diagnostics.
///
/// Diagnostics are written to standard error. The operation fails when source discovery fails or
/// validation produces any error-level diagnostic.
pub fn check_workspace(root: &Path, policy: &Policy<'_>) -> Result<usize, String> {
    let paths = source::rust_source_paths(root)?;

    validate_workspace(root, &paths, policy)
}

fn fix_sources(paths: &[PathBuf]) -> Result<usize, String> {
    let results = paths
        .par_iter()
        .map(|path| {
            let source = read_source(path)?;

            let (fixed, source_fix_count) =
                blank_line::fix_source(&source).map_err(|error| format!("{}: {error}", path.display()))?;

            if source_fix_count > 0 {
                replace_source(path, fixed.as_bytes()).map_err(|error| source::io_error("write", path, error))?;
            }

            Ok(source_fix_count)
        })
        .collect::<Vec<Result<usize, String>>>();

    results
        .into_iter()
        .try_fold(0, |total, result| result.map(|count| total + count))
}

fn replace_source(path: &Path, contents: &[u8]) -> io::Result<()> {
    let permissions = std::fs::metadata(path)?.permissions();

    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;

    temporary.write_all(contents)?;
    temporary.as_file().set_permissions(permissions)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;

    Ok(())
}

/// What the check of one source file needs to know about the whole workspace.
struct Context<'a> {
    failure_policy: failure::Policy,
    /// Files that only `#[cfg(test)]` modules of other files declare. The directory beside such a file is test-only too.
    test_files: Vec<PathBuf>,
    root: &'a Path,
    policy: &'a Policy<'a>,
}

impl Context<'_> {
    fn is_test_source(&self, path: &Path) -> bool {
        source::is_test_source(path)
            || path.components().any(|component| component.as_os_str() == "fixtures")
            || self
                .test_files
                .iter()
                .any(|file| path == file || path.starts_with(file.with_extension("")))
    }
}

fn find_test_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let files = paths
        .par_iter()
        .map(|path| {
            let source = read_source(path)?;
            let file = SourceFile::parse(&source, Edition::Edition2024).tree();

            Ok(module_files::test_only_files(path, &source, &file))
        })
        .collect::<Result<Vec<_>, String>>()?;

    Ok(files.into_iter().flatten().collect())
}

fn validate_workspace(root: &Path, paths: &[PathBuf], policy: &Policy<'_>) -> Result<usize, String> {
    let context = Context {
        failure_policy: failure::Policy::from_paths(paths)?,
        test_files: find_test_files(paths)?,
        root,
        policy,
    };

    let results = paths
        .par_iter()
        .map(|path| {
            let source = read_source(path)?;
            let diagnostics = source_diagnostics(path, &source, &context)?;

            let relative_path = path.strip_prefix(root).unwrap_or(path);

            diagnostics
                .iter()
                .map(|diagnostic| {
                    format_diagnostic(relative_path, &source, diagnostic)
                        .map(|message| (message, diagnostic.rule.severity() == Severity::Error))
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Vec<Result<Vec<(String, bool)>, String>>>();

    let mut error_count = 0;
    let mut warning_count = 0;

    for result in results {
        for (message, is_error) in result? {
            eprintln!("{message}");

            if is_error {
                error_count += 1;
            } else {
                warning_count += 1;
            }
        }
    }

    if error_count == 0 {
        Ok(warning_count)
    } else {
        Err(format!("style validation failed with {error_count} error(s)"))
    }
}

fn source_diagnostics(path: &Path, source: &str, context: &Context<'_>) -> Result<Vec<Diagnostic>, String> {
    let file = SourceFile::parse(source, Edition::Edition2024).tree();
    let mut diagnostics = blank_line::check_syntax(source, file.syntax());

    diagnostics.extend(structure::check(path, source, &file));
    diagnostics.extend(failure::check_categories(path, source, &file, &context.failure_policy));
    diagnostics.extend(failure::check_discards(path, source, &file));
    diagnostics.extend(comment::check(&file));

    let policy = context.policy;
    let relative = path.strip_prefix(context.root).unwrap_or(path);

    diagnostics.extend(module_files::check_sibling_prefix(path));
    diagnostics.extend(module_files::check_separate_tests(path, source, &file)?);

    if !context.is_test_source(path) {
        let test_ranges = source::test_only_ranges(&file, source);

        diagnostics.extend(global_state::check(&file, &test_ranges));
        diagnostics.extend(names::check_abbreviations(&file, &test_ranges, policy.abbreviations));

        diagnostics.extend(names::check_reserved_words(
            relative,
            &file,
            &test_ranges,
            policy.reserved_words,
        ));
    }

    diagnostics.extend(unsafe_code::check(relative, &file, policy.unsafe_directories));

    let mut diagnostics = exemption::apply(source, &file, diagnostics);

    diagnostics.sort_by_key(|diagnostic| (diagnostic.offset, diagnostic.rule));
    diagnostics.dedup();

    Ok(diagnostics)
}

fn read_source(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| source::io_error("read", path, error))
}

fn format_diagnostic(path: &Path, source_text: &str, diagnostic: &Diagnostic) -> Result<String, String> {
    let offset = source::text_offset(diagnostic.offset);
    let line_starts = source::line_starts(source_text);

    let Some(line_index) = source::line_index(&line_starts, offset) else {
        return Err(format!("style diagnostic offset is outside {}", path.display()));
    };

    let Some(line_start) = line_starts.get(line_index) else {
        return Err(format!("style diagnostic offset is outside {}", path.display()));
    };

    let line = line_index + 1;
    let column = offset - line_start + 1;

    let mut rendered = format!(
        "{}:{line}:{column}: {}[style/{}]: {}",
        path.display(),
        diagnostic.rule.severity().label(),
        diagnostic.rule.identifier(),
        diagnostic.message
    );

    if let Some(help) = &diagnostic.help {
        rendered.push_str("\n  help: ");
        rendered.push_str(help);
    }

    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ra_ap_syntax::TextSize;

    use super::format_diagnostic;
    use crate::diagnostic::{Diagnostic, Rule};

    /// Creates a test directory beneath `target/test-tmp` because this tool stays independent of repository crates.
    fn temporary_directory() -> tempfile::TempDir {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("rust-style must live two levels beneath the repository root")
            .join("target/test-tmp");

        std::fs::create_dir_all(&parent).expect("test temporary root must be created");

        tempfile::tempdir_in(parent).expect("test temporary directory must be created")
    }

    #[test]
    fn source_discovery_skips_the_build_output_of_every_cargo_workspace() {
        let directory = temporary_directory();
        let root = directory.path();

        for file in [
            "Cargo.toml",
            "target/debug/build/out.rs",
            "fuzz/Cargo.toml",
            "fuzz/src/main.rs",
            "fuzz/target/cargo/debug/build/out.rs",
            "crates/example/src/lib.rs",
            "crates/example/src/target/module.rs",
        ] {
            let path = root.join(file);

            std::fs::create_dir_all(path.parent().expect("fixture file must have a parent"))
                .expect("fixture directory must be created");

            std::fs::write(path, "").expect("fixture file must be written");
        }

        assert_eq!(
            crate::source::rust_source_paths(root).expect("fixture sources must be discoverable"),
            [
                root.join("crates/example/src/lib.rs"),
                root.join("crates/example/src/target/module.rs"),
                root.join("fuzz/src/main.rs"),
            ]
        );
    }

    #[test]
    fn source_replacement_preserves_permissions_and_cleans_failed_staging() {
        let directory = temporary_directory();
        let path = directory.path().join("example.rs");

        std::fs::write(&path, "original").expect("fixture contents must be written");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640))
                .expect("fixture permissions must be updated");
        }

        let permissions = std::fs::metadata(&path)
            .expect("fixture metadata must be readable")
            .permissions();

        super::replace_source(&path, b"replacement").expect("fixture source replacement must succeed");

        assert_eq!(std::fs::read(&path).expect("fixture contents must be readable"), b"replacement");

        let replaced = std::fs::metadata(&path)
            .expect("fixture metadata must be readable")
            .permissions();

        // Windows permissions also carry inherited attributes such as the indexing hint,
        // which a new file does not keep. Only the access permissions must survive.
        assert_eq!(replaced.readonly(), permissions.readonly());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(replaced.mode(), permissions.mode());
        }

        let blocked = directory.path().join("directory.rs");

        std::fs::create_dir(&blocked).expect("fixture directory must be created");

        std::fs::write(blocked.join("retained"), "original").expect("fixture contents must be written");

        assert!(super::replace_source(&blocked, b"replacement").is_err());

        assert_eq!(
            std::fs::read(blocked.join("retained")).expect("fixture contents must be readable"),
            b"original"
        );

        assert_eq!(
            std::fs::read_dir(directory.path())
                .expect("fixture directory entries must be readable")
                .count(),
            2
        );
    }

    #[cfg(windows)]
    #[test]
    fn locked_source_survives_failed_replacement() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 1;

        let directory = temporary_directory();
        let path = directory.path().join("example.rs");

        std::fs::write(&path, "original").expect("fixture contents must be written");

        let permissions = std::fs::metadata(&path)
            .expect("fixture metadata must be readable")
            .permissions();

        let lock = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .expect("fixture file must open");

        assert!(super::replace_source(&path, b"replacement").is_err());

        assert_eq!(std::fs::read(&path).expect("fixture contents must be readable"), b"original");

        assert_eq!(
            std::fs::metadata(&path)
                .expect("fixture metadata must be readable")
                .permissions(),
            permissions
        );

        assert_eq!(
            std::fs::read_dir(directory.path())
                .expect("fixture directory entries must be readable")
                .count(),
            1
        );

        drop(lock);
    }

    #[test]
    fn workspace_fixes_replace_source_and_are_idempotent() {
        let directory = temporary_directory();
        let path = directory.path().join("example.rs");
        let source = "fn example() {\n    let value = 1;\n    return value;\n}\n";

        std::fs::write(&path, source).expect("fixture contents must be written");

        let (expected, fixes) = crate::blank_line::fix_source(source).expect("fixture source fixes must converge");

        assert!(fixes > 0);

        assert_eq!(
            super::fix_sources(std::slice::from_ref(&path)).expect("fixture workspace fixes must succeed"),
            fixes
        );

        assert_eq!(std::fs::read_to_string(&path).expect("fixture text must be readable"), expected);

        assert_eq!(super::fix_sources(&[path]).expect("fixture workspace fixes must succeed"), 0);
    }

    #[test]
    fn diagnostics_use_compiler_style_locations_severity_and_help() {
        let source = "fn example() {}\n";

        let diagnostic = Diagnostic::new(Rule::LegacyModRs, TextSize::new(3)).with_help("use the modern module layout");

        let rendered = match format_diagnostic(Path::new("src/mod.rs"), source, &diagnostic) {
            Ok(rendered) => rendered,
            Err(error) => panic!("diagnostic should render: {error}"),
        };

        assert_eq!(
            rendered,
            "src/mod.rs:1:4: error[style/legacy-mod-rs]: legacy mod.rs module layout is not allowed\n  help: use the modern module layout"
        );
    }
}
