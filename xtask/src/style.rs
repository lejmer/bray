use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::{command, workspace};

pub(crate) fn run(mut arguments: impl Iterator<Item = String>) -> ExitCode {
    let result = (|| {
        let (check_only, deny_warnings) = match arguments.next().as_deref() {
            None => (false, false),
            Some("check") => match arguments.next().as_deref() {
                None => (true, false),
                Some("--deny-warnings") => {
                    command::reject_trailing_argument(arguments)?;

                    (true, true)
                }
                Some(argument) => return Err(format!("unexpected style check argument: {argument}")),
            },
            Some(action) => return Err(format!("unexpected style command: {action}")),
        };

        let root = workspace::root()?;

        crate::progress::run("Checking compiled fixture source filenames", || {
            check_fixture_source_names(&root)
        })?;

        crate::progress::run("Checking Cargo manifests", || crate::manifests::check_feature_comments(&root))?;
        crate::progress::run("Checking for other build systems", || crate::build_systems::check(&root))?;

        if check_only {
            crate::progress::run("Checking Rust formatting", || rustfmt(&root, true))?;
            crate::progress::run("Checking Rust structural style", || check_rust_style(&root, deny_warnings))?;

            crate::progress::run("Checking the generated TextMate grammar", || {
                crate::editor::grammar::check(&root)
            })?;

            crate::progress::run("Checking C formatting", || crate::c_format::run(&root, true))?;

            crate::source_format::check_workspace(&root)
        } else {
            // Rustfmt runs first so that the structural blank-line fixes apply to its final layout.
            crate::progress::run("Formatting Rust sources", || rustfmt(&root, false))?;

            crate::progress::run("Applying Rust structural style", || {
                rust_style::fix_workspace(&root, &RUST_POLICY)
            })?;

            crate::progress::run("Generating the TextMate grammar", || crate::editor::grammar::write(&root))?;

            crate::progress::run("Formatting C sources", || crate::c_format::run(&root, false))?;

            crate::source_format::write_workspace(&root)
        }
    })();

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

/// What the structural checks need to know about this repository.
const RUST_POLICY: rust_style::Policy<'_> = rust_style::Policy {
    abbreviations: &[
        ("diag", "diagnostic"),
        ("idx", "index"),
        ("src", "source"),
        ("sym", "symbol"),
    ],
    reserved_words: &[rust_style::ReservedWord {
        forms: ["fact", "facts"],
        meaning: "a result of the query system, or something that is provable at a point of a program",
        directories: &[
            "crates/bray-checker",
            "crates/bray-compilation",
            "crates/bray-package-interface/src/semantic",
            "crates/bray-symbols/src/semantic",
        ],
    }],
    unsafe_directories: &[
        "crates/bray-codegen-llvm",
        "crates/bray-platform-abi",
        "crates/bray-platform-abi-support",
        "crates/bray-platform-abi-temporal",
        "crates/bray-runtime",
        "crates/bray-runtime-adapter",
        // The native test programs call the runtime through its native interface.
        "xtask/fixtures",
    ],
};

/// Checks the Rust structural style. Warnings fail the check only when `deny_warnings` is set, which CI uses.
fn check_rust_style(root: &Path, deny_warnings: bool) -> Result<(), String> {
    let warning_count = rust_style::check_workspace(root, &RUST_POLICY)?;

    if deny_warnings && warning_count > 0 {
        return Err(format!(
            "style check found {warning_count} warning(s) and --deny-warnings rejects them"
        ));
    }

    Ok(())
}

/// Workspaces whose members rustfmt formats. `fuzz` is a separate Cargo workspace that the root does not reach.
/// Rustfmt formats only files that a crate target reaches through `mod` declarations, which leaves standalone fixtures
/// and `include!`d sources unformatted.
const RUSTFMT_MANIFESTS: [&str; 2] = ["Cargo.toml", "fuzz/Cargo.toml"];

fn rustfmt(root: &Path, check_only: bool) -> Result<(), String> {
    let mut failures = Vec::new();

    for manifest in RUSTFMT_MANIFESTS {
        let mut command = Command::new("cargo");

        command
            .current_dir(root)
            .args(["fmt", "--manifest-path"])
            .arg(root.join(manifest));

        if check_only {
            command.arg("--check");
        }

        let status = command
            .status()
            .map_err(|error| format!("could not start cargo fmt: {error}"))?;

        if !status.success() {
            failures.push(if check_only {
                format!("rustfmt rejected the Rust sources of {manifest}. Run `cargo xtask style` to format them")
            } else {
                format!("cargo fmt failed for {manifest} with status {status}")
            });
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn check_fixture_source_names(root: &Path) -> Result<(), String> {
    let mut invalid = Vec::new();

    collect_invalid_fixture_names(&root.join("xtask/fixtures"), &mut invalid)?;
    invalid.sort_unstable();

    if invalid.is_empty() {
        return Ok(());
    }

    Err(invalid
        .iter()
        .map(|path| format!("compiled fixture source filename must use kebab-case: {}", path.display()))
        .collect::<Vec<_>>()
        .join("\n"))
}

fn collect_invalid_fixture_names(directory: &Path, invalid: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(directory).map_err(|error| workspace::io_error("read directory", directory, error))?;

    for entry in entries {
        let entry = entry.map_err(|error| workspace::io_error("read directory entry", directory, error))?;

        let path = entry.path();

        let kind = entry
            .file_type()
            .map_err(|error| workspace::io_error("inspect", &path, error))?;

        if kind.is_dir() {
            if !matches!(entry.file_name().to_str(), Some("build" | "target")) {
                collect_invalid_fixture_names(&path, invalid)?;
            }
        } else if is_compiled_source(&path)
            && path.file_stem().and_then(|stem| stem.to_str()).is_none_or(|stem| {
                !stem.split('-').all(|word| {
                    !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                })
            })
        {
            invalid.push(path);
        }
    }

    Ok(())
}

fn is_compiled_source(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "bray"
                    | "c"
                    | "cc"
                    | "cpp"
                    | "cxx"
                    | "c++"
                    | "h"
                    | "hh"
                    | "hpp"
                    | "hxx"
                    | "h++"
                    | "rs"
                    | "s"
                    | "asm"
                    | "ll"
            )
        })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{check_fixture_source_names, check_rust_style};

    fn write_file(root: &Path, relative: &str) {
        let path = root.join(relative);

        fs::create_dir_all(path.parent().expect("fixture parent")).expect("fixture directory");
        fs::write(path, []).expect("fixture file");
    }

    #[test]
    fn accepts_compiled_scenarios_headers_and_structural_entry_names() {
        let root = crate::workspace::temporary_directory();

        for file in [
            "xtask/fixtures/main.bray",
            "xtask/fixtures/project/src/main.rs",
            "xtask/fixtures/project/src/lib.rs",
            "xtask/fixtures/project/build.rs",
            "xtask/fixtures/async-tasks.bray",
            "xtask/fixtures/static-storage-host.c",
            "xtask/fixtures/static-storage-host.h",
            "xtask/fixtures/native-peer.cpp",
            "xtask/fixtures/runtime-smoke.rs",
            "xtask/fixtures/entry-i32.bray",
            "xtask/fixtures/cxx/scenario-2.cxx",
            "xtask/fixtures/cxx/scenario-2.hpp",
            "xtask/fixtures/assembly/entry-point.S",
            "xtask/fixtures/llvm/native-input.ll",
        ] {
            write_file(root.path(), file);
        }

        assert_eq!(check_fixture_source_names(root.path()), Ok(()));
    }

    #[test]
    fn rejects_mixed_names_across_compiled_languages_in_path_order() {
        let root = crate::workspace::temporary_directory();

        let files = [
            "nested/invalid_name.bray",
            "upper/InvalidName.c",
            "double--hyphen.cpp",
            "trailing-.rs",
            "header_name.h",
            "-leading.cc",
            "space name.cxx",
            "Upper.CPP",
            "header_name.hpp",
            "unicode-\u{e9}.s",
            "llvm_ir.ll",
        ];

        for file in files {
            write_file(root.path(), &format!("xtask/fixtures/{file}"));
        }

        let error = check_fixture_source_names(root.path()).expect_err("invalid names must fail");
        let lines = error.lines().collect::<Vec<_>>();

        assert_eq!(lines.len(), files.len());
        assert!(lines.windows(2).all(|pair| pair[0] <= pair[1]));

        for file in files {
            let name = Path::new(file)
                .file_name()
                .expect("fixture filename")
                .to_str()
                .expect("UTF-8 test filename");

            assert!(error.contains(name), "missing invalid filename {file}: {error}");
        }
    }

    #[test]
    fn leaves_production_corpus_data_and_generated_output_names_outside_the_rule() {
        let root = crate::workspace::temporary_directory();

        for file in [
            "standard-library/std/src/some_module.bray",
            "crates/example/src/some_module.rs",
            "fuzz/corpus/parser/token_name.bray",
            "crates/bray-parser/tests/fixtures/token_name.bray",
            "xtask/fixtures/coverage_data.json",
            "xtask/fixtures/README.md",
            "xtask/fixtures/project/build/generated_input.c",
            "xtask/fixtures/project/target/generated_input.rs",
        ] {
            write_file(root.path(), file);
        }

        assert_eq!(check_fixture_source_names(root.path()), Ok(()));
    }

    #[test]
    fn preserves_the_directory_and_io_cause_when_fixtures_cannot_be_read() {
        let root = crate::workspace::temporary_directory();

        write_file(root.path(), "xtask/fixtures");

        let error = check_fixture_source_names(root.path()).expect_err("fixture root is a file");

        assert!(error.contains(&root.path().join("xtask/fixtures").display().to_string()));
        assert!(error.contains("read directory"));
    }

    #[test]
    fn deny_warnings_turns_rust_style_warnings_into_a_failure() {
        let root = crate::workspace::temporary_directory();

        let module = (0..801)
            .map(|index| format!("const VALUE_{index}: u8 = 0;\n"))
            .collect::<String>();

        fs::create_dir_all(root.path().join("src")).expect("source directory");
        fs::write(root.path().join("src/values.rs"), module).expect("large module");

        assert_eq!(check_rust_style(root.path(), false), Ok(()));

        let failure = check_rust_style(root.path(), true).expect_err("--deny-warnings must reject the warning");

        assert!(failure.contains("1 warning(s)"), "{failure}");
    }
}
