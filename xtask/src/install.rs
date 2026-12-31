use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use bray_target::NativeTarget;

use crate::{command, progress, workspace};

const USAGE: &str = "usage: cargo xtask install [--root <directory>]";

/// The file from which `brayc` loads LLVM on Windows. The build puts it beside the built compiler.
const WINDOWS_LLVM_LIBRARY: &str = "LLVM-C.dll";

pub(crate) fn run(arguments: impl Iterator<Item = String>) -> ExitCode {
    match installation_root(arguments).and_then(|root| install(&root)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

fn installation_root(mut arguments: impl Iterator<Item = String>) -> Result<PathBuf, String> {
    let root = match arguments.next().as_deref() {
        None => cargo_installation_root(|name| std::env::var_os(name).map(PathBuf::from), std::env::home_dir())?,
        Some("--root") => {
            let root = arguments
                .next()
                .ok_or_else(|| format!("--root needs a directory\n{USAGE}"))?;

            command::reject_trailing_argument(arguments)?;

            PathBuf::from(root)
        }
        Some(argument) => return Err(format!("unexpected argument: {argument}\n{USAGE}")),
    };

    std::path::absolute(&root).map_err(|error| workspace::io_error("resolve", &root, error))
}

/// Returns the directory in which `cargo install` puts programs. Its `bin` directory is on `PATH` when Rust is
/// installed with `rustup`.
fn cargo_installation_root(
    variable: impl Fn(&str) -> Option<PathBuf>,
    home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    variable("CARGO_INSTALL_ROOT")
        .or_else(|| variable("CARGO_HOME"))
        .or_else(|| home.map(|home| home.join(".cargo")))
        .ok_or_else(|| format!("the home directory is unknown, so name a directory with --root\n{USAGE}"))
}

/// Builds the toolchain of this checkout and installs it beneath `destination`.
fn install(destination: &Path) -> Result<(), String> {
    let root = workspace::root()?;

    progress::run("Preparing LLVM", bray_llvm_toolchain::provision)?;

    let mut files = build_executables(&root)?;

    if cfg!(windows) {
        files.push(workspace::task_directory().join(WINDOWS_LLVM_LIBRARY));
    }

    let library = destination.join("lib").join("bray");

    build_runtime(&library.join("runtime"))?;
    build_standard_library(&library.join("standard-library"))?;

    let binaries = destination.join("bin");

    install_files(&files, &binaries)?;

    println!("Installed Bray in {}. The programs are in {}.", destination.display(), binaries.display());

    Ok(())
}

/// Builds every executable of the toolchain in the Cargo profile of this executable and returns their paths. `bray`
/// finds the others beside itself.
pub(crate) fn build_executables(root: &Path) -> Result<Vec<PathBuf>, String> {
    let task_profile = workspace::task_profile();
    let mut executables = Vec::new();

    // Selecting binaries keeps the default members' feature set, which the task executables share. The formatter and
    // the language server are not default members.
    for (names, profile, selection) in [
        (&["bray", "brayc"][..], &*task_profile, &["--bin", "bray", "--bin", "brayc"][..]),
        (&["brayfmt"], &task_profile, &["--package", "brayfmt"]),
        (&["bray-lsp"], server_profile(&task_profile), &["--package", "bray-lsp"]),
    ] {
        let mut cargo = Command::new("cargo");

        cargo
            .current_dir(root)
            .args(["build", "--profile", profile])
            .args(selection);

        progress::run(&format!("Building {}", names.join(" and ")), || {
            command::require_status(cargo, "cargo build")
        })?;

        let task_directory = workspace::task_directory();

        let directory = if profile == task_profile {
            task_directory
        } else {
            task_directory.with_file_name(profile)
        };

        executables.extend(
            names
                .iter()
                .map(|name| directory.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))),
        );
    }

    Ok(executables)
}

/// Names the Cargo profile for the language server. It contains a panic to one request, so the `dist` profile, which
/// doesn't unwind a panic, can't build it.
fn server_profile(task_profile: &str) -> &str {
    match task_profile {
        "dist" => "dist-server",
        profile => profile,
    }
}

/// Copies `files` into `directory`. Each file replaces the installed one in one step, so a program never runs from a
/// partial copy.
fn install_files(files: &[PathBuf], directory: &Path) -> Result<(), String> {
    std::fs::create_dir_all(directory).map_err(|error| workspace::io_error("create", directory, error))?;

    for file in files {
        let name = file.file_name().expect("a built file must have a name");
        let destination = directory.join(name);

        let copy = tempfile::NamedTempFile::new_in(directory)
            .map_err(|error| workspace::io_error("create a file in", directory, error))?
            .into_temp_path();

        std::fs::copy(file, &copy).map_err(|error| workspace::io_error("copy", file, error))?;

        copy.persist(&destination).map_err(|error| {
            let error = workspace::io_error("replace", &destination, error.error);

            if cfg!(windows) {
                format!("{error}. Windows can't replace a program that is running, so close editors that use Bray")
            } else {
                error
            }
        })?;
    }

    Ok(())
}

/// Builds the runtime for the host at `output`.
fn build_runtime(output: &Path) -> Result<(), String> {
    command::run_compiler_task(
        "runtime-artifact",
        ["build", "--output", command::utf8_argument(output)?]
            .into_iter()
            .map(str::to_owned),
    )
}

/// Builds the standard library for the host at `output`.
pub(crate) fn build_standard_library(output: &Path) -> Result<(), String> {
    let target = NativeTarget::current().ok_or("the host is not a supported native target")?;

    command::run_compiler_task(
        "standard-library",
        [
            "build",
            "--output",
            command::utf8_argument(output)?,
            "--target",
            target.as_str(),
        ]
        .into_iter()
        .map(str::to_owned),
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{cargo_installation_root, install_files, installation_root, server_profile};
    use crate::workspace;

    #[test]
    fn the_toolchain_goes_where_cargo_installs_programs() {
        let home = || Some(PathBuf::from("home"));

        assert_eq!(cargo_installation_root(|_| None, home()), Ok(Path::new("home").join(".cargo")));

        assert_eq!(
            cargo_installation_root(|name| (name == "CARGO_HOME").then(|| PathBuf::from("cargo")), home()),
            Ok(PathBuf::from("cargo"))
        );

        assert_eq!(
            cargo_installation_root(|name| Some(PathBuf::from(name)), home()),
            Ok(PathBuf::from("CARGO_INSTALL_ROOT"))
        );

        assert!(cargo_installation_root(|_| None, None).is_err());
    }

    #[test]
    fn a_named_directory_receives_the_toolchain() {
        let selected = |arguments: &[&str]| installation_root(arguments.iter().map(|&argument| argument.to_owned()));

        assert_eq!(selected(&["--root", "toolchain"]), Ok(std::path::absolute("toolchain").unwrap()));

        for rejected in [&["--root"][..], &["toolchain"], &["--root", "toolchain", "extra"]] {
            assert!(selected(rejected).is_err(), "{rejected:?}");
        }
    }

    #[test]
    fn installed_files_replace_earlier_ones_and_leave_nothing_else() {
        let directory = workspace::temporary_directory();
        let built = directory.path().join("bray");
        let binaries = directory.path().join("installed").join("bin");

        for contents in ["old", "new"] {
            std::fs::write(&built, contents).unwrap();

            install_files(std::slice::from_ref(&built), &binaries).unwrap();

            assert_eq!(std::fs::read_to_string(binaries.join("bray")).unwrap(), contents);
        }

        assert_eq!(std::fs::read_dir(&binaries).unwrap().count(), 1);
    }

    #[test]
    fn the_language_server_is_built_in_a_profile_that_unwinds() {
        assert_eq!(server_profile("dist"), "dist-server");
        assert_eq!(server_profile("tooling"), "tooling");
    }
}
