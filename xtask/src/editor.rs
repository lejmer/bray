//! Builds and packages the VS Code extension in `editors/vscode`.
//!
//! npm runs only for the extension and only through these tasks, so `cargo test` never needs Node.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::{command, progress, workspace};

const EXTENSION_DIRECTORY: &str = "editors/vscode";

const USAGE: &str = "usage: cargo xtask editor <build | grammar [check] | package [--output <file.vsix>]>";

pub(crate) fn run(mut arguments: impl Iterator<Item = String>) -> ExitCode {
    let result = match arguments.next().as_deref() {
        Some("build") => command::reject_trailing_argument(arguments)
            .and_then(|()| workspace::root())
            .and_then(|root| build(&root)),
        Some("grammar") => grammar(arguments),
        Some("package") => package_output(arguments).and_then(|output| package(&workspace::root()?, output)),
        Some(action) => Err(format!("unexpected editor command: {action}\n{USAGE}")),
        None => Err(USAGE.to_owned()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

/// Writes the TextMate grammar from the language specification, or checks that the committed one is current.
fn grammar(mut arguments: impl Iterator<Item = String>) -> Result<(), String> {
    let check = match arguments.next().as_deref() {
        None => false,
        Some("check") => true,
        Some(argument) => return Err(format!("unexpected argument: {argument}\n{USAGE}")),
    };

    command::reject_trailing_argument(arguments)?;

    let root = workspace::root()?;

    if check {
        progress::run("Checking the generated TextMate grammar", || {
            crate::editor_grammar::check(&root)
        })
    } else {
        progress::run("Generating the TextMate grammar", || crate::editor_grammar::write(&root))
    }
}

/// Installs the locked npm dependencies and compiles the extension.
fn build(root: &Path) -> Result<(), String> {
    let directory = root.join(EXTENSION_DIRECTORY);

    progress::run("Installing the locked extension dependencies", || {
        command::require_success(npm(&directory, &["ci", "--no-audit", "--no-fund"]), "npm ci").map(drop)
    })?;

    progress::run("Compiling the VS Code extension", || {
        command::require_success(npm(&directory, &["run", "compile"]), "npm run compile").map(drop)
    })
}

/// Builds the extension and packages it as a `.vsix` file that VS Code installs.
fn package(root: &Path, output: Option<PathBuf>) -> Result<(), String> {
    let directory = root.join(EXTENSION_DIRECTORY);

    let output = match output {
        Some(output) => output,
        None => workspace::cargo_target(root).join("editors").join("bray.vsix"),
    };

    build(root)?;

    // The package carries the repository license. The copy is ignored by Git.
    let license = directory.join("LICENSE");

    std::fs::copy(root.join("LICENSE"), &license).map_err(|error| workspace::io_error("copy", &license, error))?;

    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|error| workspace::io_error("create", parent, error))?;
    }

    let output_argument = output
        .to_str()
        .ok_or_else(|| format!("the package path is not valid UTF-8: {}", output.display()))?;

    progress::run("Packaging the VS Code extension", || {
        command::require_success(npm(&directory, &["run", "package", "--", output_argument]), "npm run package")
            .map(drop)
    })?;

    println!("packaged {}", output.display());

    Ok(())
}

fn package_output(mut arguments: impl Iterator<Item = String>) -> Result<Option<PathBuf>, String> {
    match arguments.next().as_deref() {
        None => Ok(None),
        Some("--output") => {
            let output = arguments.next().ok_or_else(|| format!("--output needs a file\n{USAGE}"))?;

            command::reject_trailing_argument(arguments)?;

            std::path::absolute(&output)
                .map(Some)
                .map_err(|error| format!("could not resolve {output}: {error}"))
        }
        Some(argument) => Err(format!("unexpected argument: {argument}\n{USAGE}")),
    }
}

fn npm(directory: &Path, arguments: &[&str]) -> Command {
    // npm is a batch script on Windows, and process creation does not search for batch scripts by extension.
    let mut command = Command::new(if cfg!(windows) {
        "npm.cmd"
    } else {
        "npm"
    });

    command.current_dir(directory).args(arguments);

    command
}
