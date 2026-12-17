//! Sets up editors to use the Bray language server. Each editor has its own command, such as
//! `cargo xtask editor vscode`. VS Code is the only editor so far, and its extension lives in `editors/vscode`.
//!
//! npm runs only for the extension and only through these tasks, so `cargo test` never needs Node.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use bray_target::NativeTarget;

use crate::{command, progress, workspace};

const EXTENSION_DIRECTORY: &str = "editors/vscode";

/// The file in the extension package that names the `bray` executable the extension starts when the `bray.path`
/// setting is empty. Only `install` writes it.
const BRAY_EXECUTABLE_FILE: &str = "out/bray-executable";

const USAGE: &str = "usage: cargo xtask editor vscode <build | package [--output <file.vsix>] | install>";

pub(crate) fn run(mut arguments: impl Iterator<Item = String>) -> ExitCode {
    let result = match arguments.next().as_deref() {
        Some("vscode") => vscode(arguments),
        Some(editor) => Err(format!("unsupported editor: {editor}\n{USAGE}")),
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

fn vscode(mut arguments: impl Iterator<Item = String>) -> Result<(), String> {
    match arguments.next().as_deref() {
        Some("build") => {
            command::reject_trailing_argument(arguments)?;

            build(&workspace::root()?)
        }
        Some("package") => {
            let output = package_output(arguments)?;
            let root = workspace::root()?;
            let output = output.unwrap_or_else(|| default_package(&root));

            package(&root, &output, None)
        }
        Some("install") => {
            command::reject_trailing_argument(arguments)?;

            install(&workspace::root()?)
        }
        Some(action) => Err(format!("unexpected VS Code command: {action}\n{USAGE}")),
        None => Err(USAGE.to_owned()),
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
///
/// With `bray`, the package records that executable for the extension to start when the `bray.path` setting is empty.
/// Without it, the extension finds `bray` on `PATH`.
fn package(root: &Path, output: &Path, bray: Option<&Path>) -> Result<(), String> {
    let directory = root.join(EXTENSION_DIRECTORY);

    build(root)?;

    // The package carries the repository license. The copy is ignored by Git.
    let license = directory.join("LICENSE");

    std::fs::copy(root.join("LICENSE"), &license).map_err(|error| workspace::io_error("copy", &license, error))?;

    // Write or remove the recorded executable, so a package never keeps the one from an earlier install.
    let recorded = directory.join(BRAY_EXECUTABLE_FILE);

    match bray {
        Some(bray) => std::fs::write(&recorded, utf8_argument(bray)?)
            .map_err(|error| workspace::io_error("write", &recorded, error))?,
        None => match std::fs::remove_file(&recorded) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(workspace::io_error("remove", &recorded, error));
            }
            _ => {}
        },
    }

    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|error| workspace::io_error("create", parent, error))?;
    }

    let output_argument = utf8_argument(output)?;

    progress::run("Packaging the VS Code extension", || {
        command::require_success(npm(&directory, &["run", "package", "--", output_argument]), "npm run package")
            .map(drop)
    })?;

    println!("packaged {}", output.display());

    Ok(())
}

/// Builds `bray`, `brayc`, `bray-lsp` and the host standard library beside the task executable, then installs the
/// extension with that `bray` recorded in it. The user's VS Code settings stay unchanged.
fn install(root: &Path) -> Result<(), String> {
    let tools = workspace::task_directory();
    let profile = workspace::task_profile();

    let target = NativeTarget::current().ok_or("the host is not a supported native target")?;

    // Selecting binaries keeps the default members' feature set, which the task executables share. `bray-lsp` is not
    // a default member, and `bray lsp` finds it beside `bray`.
    progress::run("Building bray and brayc", || {
        command::require_status(
            cargo(
                root,
                &[
                    "build",
                    "--profile",
                    &profile,
                    "--bin",
                    "bray",
                    "--bin",
                    "brayc",
                ],
            ),
            "cargo build",
        )
    })?;

    progress::run("Building bray-lsp", || {
        command::require_status(
            cargo(root, &["build", "--profile", &profile, "--package", "bray-lsp"]),
            "cargo build",
        )
    })?;

    // A `bray` outside a `bin` directory uses its own directory as the toolchain root.
    let standard_library = tools.join("lib").join("bray").join("standard-library");

    command::run_compiler_task(
        "standard-library",
        [
            "build".to_owned(),
            "--output".to_owned(),
            utf8_argument(&standard_library)?.to_owned(),
            "--target".to_owned(),
            target.as_str().to_owned(),
        ]
        .into_iter(),
    )?;

    let bray = tools.join(format!("bray{}", std::env::consts::EXE_SUFFIX));
    let output = default_package(root);

    package(root, &output, Some(&bray))?;

    let output_argument = utf8_argument(&output)?;

    progress::run("Installing the VS Code extension", || {
        command::require_success(
            code(&["--install-extension", output_argument, "--force"]),
            "code --install-extension",
        )
        .map(drop)
    })?;

    println!(
        "VS Code now starts {} unless the bray.path setting names another executable. Open a folder that contains \
         bray-workspace.json, such as examples/hello_world.",
        bray.display()
    );

    Ok(())
}

fn default_package(root: &Path) -> PathBuf {
    workspace::cargo_target(root).join("editors").join("bray.vsix")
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

fn utf8_argument(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("the path is not valid UTF-8: {}", path.display()))
}

fn cargo(root: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new("cargo");

    command.current_dir(root).args(arguments);

    command
}

fn npm(directory: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(windows_script("npm"));

    command.current_dir(directory).args(arguments);

    command
}

fn code(arguments: &[&str]) -> Command {
    let mut command = Command::new(windows_script("code"));

    command.args(arguments);

    command
}

/// Names a command-line tool that is a batch script on Windows. Process creation does not search for batch scripts by
/// extension.
fn windows_script(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.cmd")
    } else {
        name.to_owned()
    }
}
