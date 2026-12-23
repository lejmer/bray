use std::fmt::Write;
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bray_formatter::{
    FormatBytesError, FormatFileError, FormatFileFailure, FormatFileOutcome, FormatMode, FormatterConfiguration,
    format_files,
};
use bray_source::LineIndex;
use unicode_width::UnicodeWidthStr;

use crate::{command, workspace};

const MAINTAINED_SOURCE_ROOTS: &[&str] = &["standard-library", "runtime", "examples", "xtask/fixtures"];

pub(crate) fn run(mut arguments: impl Iterator<Item = String>) -> ExitCode {
    let result = match arguments.next().as_deref() {
        None => workspace::root().and_then(|root| write_workspace(&root)),
        Some("check") => command::reject_trailing_argument(arguments)
            .and_then(|()| workspace::root())
            .and_then(|root| check_workspace(&root)),
        Some("reference") => crate::formatter_reference::run(arguments),
        Some(action) => Err(format!("unexpected format command: {action}")),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

pub(crate) fn write_workspace(root: &Path) -> Result<(), String> {
    crate::progress::run("Formatting maintained Bray sources", || {
        format_workspace(root, FormatMode::Write)
    })?;

    check_names_and_files(root)
}

pub(crate) fn check_workspace(root: &Path) -> Result<(), String> {
    crate::progress::run("Checking maintained Bray source formatting", || {
        format_workspace(root, FormatMode::Check)
    })?;

    check_names_and_files(root)
}

fn check_names_and_files(root: &Path) -> Result<(), String> {
    crate::progress::run("Checking Bray names and files", || crate::bray_style::check_workspace(root))
}

fn format_workspace(root: &Path, mode: FormatMode) -> Result<(), String> {
    let paths = maintained_sources(root)?;
    let configuration = FormatterConfiguration::default();
    let worker_count = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
    let results = format_files(&paths, mode, &configuration, worker_count);
    let maximum_width = configuration.maximum_line_width().into();
    let mut failures = Vec::new();

    for (path, result) in paths.iter().zip(results) {
        match result {
            Ok(FormatFileOutcome::WouldChange) => {
                failures.push(format!("source needs formatting: {}", path.display()));
            }
            Ok(FormatFileOutcome::Unchanged | FormatFileOutcome::Written) => {
                collect_width_failures(path, maximum_width, &mut failures)?;
            }
            Err(error) => failures.push(format_failure(&error)),
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn format_failure(error: &FormatFileError) -> String {
    let path = error.path().display();

    match error.failure() {
        FormatFileFailure::Source(FormatBytesError::SyntaxErrors(errors)) => {
            let mut failure = format!("source has syntax errors and was not formatted: {path}");

            let line_index = LineIndex::new(errors.source().text())
                .expect("formatter-loaded source text fits compact source offsets");

            for diagnostic in errors.diagnostics() {
                let location = diagnostic
                    .primary_span()
                    .and_then(|span| line_index.line_column(span.resolve(errors.source()).start()))
                    .map(|start| format!(":{}:{}", start.line(), start.column()))
                    .unwrap_or_default();

                write!(failure, "\n  {path}{location}: {}", diagnostic.kind().as_str())
                    .expect("writing to a string must succeed");
            }

            failure
        }
        failure => format!("could not format {path}: {failure:?}"),
    }
}

pub(crate) fn maintained_sources(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();

    for relative_root in MAINTAINED_SOURCE_ROOTS {
        collect_sources(&root.join(relative_root), &mut paths)?;
    }

    paths.sort_unstable();

    Ok(paths)
}

/// Returns the Bray sources in a directory and the directories inside it.
pub fn bray_sources(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();

    collect_sources(directory, &mut paths)?;
    paths.sort_unstable();

    Ok(paths)
}

fn collect_sources(directory: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
    if !directory.exists() {
        return Ok(());
    }

    let entries =
        fs::read_dir(directory).map_err(|error| format!("could not read {}: {error}", directory.display()))?;

    for entry in entries {
        let entry = entry.map_err(|error| format!("could not read {}: {error}", directory.display()))?;

        let file_type = entry
            .file_type()
            .map_err(|error| format!("could not inspect {}: {error}", entry.path().display()))?;

        let path = entry.path();

        if file_type.is_dir() {
            if !is_generated_directory(&path) {
                collect_sources(&path, paths)?;
            }
        } else if file_type.is_file() && path.extension().is_some_and(|extension| extension == "bray") {
            paths.push(path);
        }
    }

    Ok(())
}

fn is_generated_directory(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| matches!(name.to_str(), Some("build" | "target")))
}

fn collect_width_failures(path: &Path, maximum_width: usize, failures: &mut Vec<String>) -> Result<(), String> {
    let source = fs::read_to_string(path).map_err(|error| format!("could not read {}: {error}", path.display()))?;

    for (index, line) in source.lines().enumerate() {
        let width = UnicodeWidthStr::width(line);

        if width > maximum_width {
            failures.push(format!(
                "formatted source exceeds {maximum_width} columns at {}:{} ({width} columns)",
                path.display(),
                index + 1
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{check_workspace, maintained_sources, write_workspace};

    #[test]
    fn write_and_check_share_the_maintained_source_selection() {
        let workspace = crate::workspace::temporary_directory();

        let example = workspace.path().join("examples/demo/src/main.bray");
        let runtime = workspace.path().join("runtime/bootstrap/src/report.bray");
        let corpus = workspace.path().join("fuzz/corpus/lexer_parser/broken.bray");
        let ignored = workspace.path().join("other/ignored.bray");

        write_source(&example, "module demo;func main(){return;}");
        write_source(&runtime, "module runtime;func entry(){return;}");
        write_source(&corpus, "module broken;func main(){let value=@;}\n");
        write_source(&ignored, "module ignored;");

        assert!(check_workspace(workspace.path()).is_err());

        write_workspace(workspace.path()).unwrap_or_else(|error| panic!("maintained source must format: {error}"));

        check_workspace(workspace.path())
            .unwrap_or_else(|error| panic!("formatted source must pass check mode: {error}"));

        let maintained = maintained_sources(workspace.path())
            .unwrap_or_else(|error| panic!("maintained sources must be discoverable: {error}"));

        assert_eq!(maintained, vec![example, runtime]);

        assert_eq!(
            fs::read_to_string(&ignored).unwrap_or_else(|error| panic!("ignored source must remain readable: {error}")),
            "module ignored;"
        );
    }

    #[test]
    fn check_fails_and_names_a_maintained_source_with_syntax_errors() {
        let workspace = crate::workspace::temporary_directory();

        // Discovered paths use the platform separator, so build the expected one by component.
        let broken = ["examples", "demo", "src", "broken.bray"]
            .iter()
            .fold(workspace.path().to_path_buf(), |path, component| path.join(component));

        write_source(
            &broken,
            r#"module broken;

func main()
{
    let value = @;
}
"#,
        );

        let error =
            check_workspace(workspace.path()).expect_err("a maintained source with syntax errors must fail check mode");

        assert!(
            error.contains(&format!("source has syntax errors and was not formatted: {}", broken.display())),
            "{error}"
        );

        assert!(error.contains(&format!("{}:5:17: ", broken.display())), "{error}");
    }

    #[test]
    fn write_mode_formats_other_sources_and_leaves_a_source_with_syntax_errors_unchanged() {
        let workspace = crate::workspace::temporary_directory();

        let broken = workspace.path().join("examples/demo/src/broken.bray");
        let valid = workspace.path().join("examples/demo/src/valid.bray");
        let broken_source = "module broken;func main(){let value=@;}";

        write_source(&broken, broken_source);
        write_source(&valid, "module valid;func main(){return;}");

        assert!(write_workspace(workspace.path()).is_err());

        assert_eq!(
            fs::read_to_string(&broken).unwrap_or_else(|error| panic!("broken source must remain readable: {error}")),
            broken_source
        );

        assert_eq!(
            fs::read_to_string(&valid).unwrap_or_else(|error| panic!("valid source must remain readable: {error}")),
            r#"module valid;

func main()
{
    return;
}
"#
        );
    }

    fn write_source(path: &Path, source: &str) {
        let parent = path.parent().unwrap_or_else(|| panic!("test source must have a parent"));

        fs::create_dir_all(parent).unwrap_or_else(|error| panic!("test source parent must be created: {error}"));

        fs::write(path, source).unwrap_or_else(|error| panic!("test source must be written: {error}"));
    }
}
