//! A `rustc` wrapper that shares one `sccache` cache between checkouts at different paths.
//!
//! `sccache` reuses a compilation only when its absolute paths match, unless its server strips a
//! base directory. The server reads that directory once at startup, so each checkout gets its own
//! server, on a port derived from the checkout root, while all servers share one cache directory.
//! Cargo runs `rustc` from the workspace root, so the nearest ancestor with a `.git` entry is the
//! checkout. Registry crates compile outside any checkout at the same path everywhere and use the
//! default server.

#![expect(clippy::print_stderr, reason = "the wrapper reports on the standard error of the `rustc` that it replaces")]

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::{env, fs};

/// The first port of the range that checkout servers use.
const FIRST_PORT: u16 = 42_000;

/// The number of ports in that range.
const PORTS: u16 = 8_000;

fn main() -> ExitCode {
    let arguments = env::args_os().skip(1).collect::<Vec<_>>();
    let crate_types = crate_types(&arguments);

    let mut command = direct_command(&arguments).unwrap_or_else(|| {
        let mut command = Command::new("sccache");

        if cfg!(windows) && builds_only_archives(&crate_types) {
            command.args(with_verbatim_out_dir(&arguments));
        } else {
            command.args(&arguments);
        }

        command
    });

    // sccache cannot cache proc-macros, and their dependents hash the linked library. The MSVC
    // linker otherwise writes a timestamp and the absolute PDB path into it, so each checkout
    // would produce a different library and miss every dependent crate.
    if cfg!(target_env = "msvc") && crate_types.contains(&"proc-macro") {
        command.args([
            "-C",
            "link-arg=/Brepro",
            "-C",
            "link-arg=/PDBALTPATH:%_PDB%",
        ]);
    }

    match env::current_dir() {
        Ok(directory) => {
            if let Some(root) = checkout_root(&directory) {
                command
                    .env("SCCACHE_BASEDIRS", &root)
                    .env("SCCACHE_SERVER_PORT", port(&root).to_string());
            }
        }
        Err(error) => {
            eprintln!(
                "bray-worktree-cache: could not read the current directory, so sccache uses its shared server: {error}"
            );
        }
    }

    match command.status() {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from),
        Err(error) => {
            eprintln!(
                "bray-worktree-cache: could not run {}: {error}",
                command.get_program().display()
            );

            ExitCode::FAILURE
        }
    }
}

/// Returns the compiler command that runs without `sccache` when Cargo passes the arguments in a response file.
///
/// Cargo does that when the command line is longer than the system allows. `sccache` expands the file and starts
/// `rustc` with the complete command line, so the build would fail.
fn direct_command(arguments: &[OsString]) -> Option<Command> {
    let (compiler, arguments) = arguments.split_first()?;

    let has_response_file = arguments.iter().any(|argument| argument.as_encoded_bytes().starts_with(b"@"));

    has_response_file.then(|| {
        let mut command = Command::new(compiler);

        command.args(arguments);

        command
    })
}

/// Returns the crate types that the wrapped `rustc` invocation builds.
fn crate_types(arguments: &[OsString]) -> Vec<&str> {
    let mut arguments = arguments.iter().filter_map(|argument| argument.to_str());
    let mut crate_types = Vec::new();

    while let Some(argument) = arguments.next() {
        let value = if argument == "--crate-type" {
            arguments.next()
        } else {
            argument.strip_prefix("--crate-type=")
        };

        crate_types.extend(value.into_iter().flat_map(|value| value.split(',')));
    }

    crate_types
}

/// Whether the invocation builds only libraries that `rustc` archives itself. `sccache` caches
/// exactly these invocations and leaves linked crate types to the compiler.
fn builds_only_archives(crate_types: &[&str]) -> bool {
    !crate_types.is_empty()
        && crate_types
            .iter()
            .all(|crate_type| matches!(*crate_type, "lib" | "rlib" | "staticlib"))
}

/// Returns the `rustc` arguments with the output directory in verbatim `\\?\` form.
///
/// `sccache` restores a cache hit by moving each output into place with Win32 calls that reject
/// paths of `MAX_PATH` characters or more unless they are verbatim, and the outputs of Cargo's
/// nested build directories reach that length. `sccache` leaves the output directory out of the
/// cache key, so the verbatim form shares cache entries with the plain one. Only archive builds
/// take this form, because the MSVC linker does not reliably open verbatim paths. A missing
/// directory keeps its plain form, because `rustc` creates it.
fn with_verbatim_out_dir(arguments: &[OsString]) -> Vec<OsString> {
    let verbatim = |directory: &OsStr| match fs::canonicalize(directory) {
        Ok(canonical) => canonical.into_os_string(),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "bray-worktree-cache: could not resolve output directory {}, so it keeps its plain form: {error}",
                    Path::new(directory).display()
                );
            }

            directory.to_owned()
        }
    };

    let mut rewritten = Vec::with_capacity(arguments.len());
    let mut arguments = arguments.iter();

    while let Some(argument) = arguments.next() {
        if argument == "--out-dir" {
            rewritten.push(argument.clone());
            rewritten.extend(arguments.next().map(|directory| verbatim(directory)));
        } else if let Some(directory) = argument.to_str().and_then(|argument| argument.strip_prefix("--out-dir=")) {
            let mut joined = OsString::from("--out-dir=");

            joined.push(verbatim(OsStr::new(directory)));
            rewritten.push(joined);
        } else {
            rewritten.push(argument.clone());
        }
    }

    rewritten
}

/// Returns the nearest ancestor that holds a Git checkout, the main one or a linked worktree.
fn checkout_root(directory: &Path) -> Option<PathBuf> {
    directory
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Derives a stable server port from the checkout root. Paths compare case-insensitively on
/// Windows, so the root is folded before hashing.
fn port(root: &Path) -> u16 {
    let key = root.as_os_str().to_ascii_lowercase();

    // FNV-1a keeps the port stable across toolchains, unlike the standard library's hasher.
    let hash = key.as_encoded_bytes().iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });

    FIRST_PORT + u16::try_from(hash % u64::from(PORTS)).expect("the port offset fits the range")
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use super::{builds_only_archives, crate_types, direct_command, port};

    #[test]
    fn response_files_go_straight_to_the_compiler() {
        let program = |arguments: &[&str]| {
            let arguments = arguments.iter().map(OsString::from).collect::<Vec<_>>();

            direct_command(&arguments).map(|command| command.get_program().to_owned())
        };

        assert_eq!(program(&["rustc", "@arguments.txt"]), Some(OsString::from("rustc")));
        assert_eq!(program(&["rustc", "--crate-name", "probe"]), None);
        assert_eq!(program(&[]), None);
    }

    #[test]
    fn only_archive_builds_qualify_in_both_argument_forms() {
        let qualifies = |arguments: &[&str]| {
            let arguments = arguments.iter().map(OsString::from).collect::<Vec<_>>();

            builds_only_archives(&crate_types(&arguments))
        };

        assert!(qualifies(&["--crate-type", "lib"]));
        assert!(qualifies(&["--crate-type=rlib,staticlib"]));
        assert!(!qualifies(&["--crate-type", "staticlib", "--crate-type=cdylib"]));
        assert!(!qualifies(&["--crate-type", "proc-macro"]));
        assert!(!qualifies(&["--crate-type", "bin"]));
        assert!(!qualifies(&["--crate-name", "build_script_build"]));
    }

    #[cfg(windows)]
    #[test]
    fn output_directories_become_verbatim_in_both_argument_forms() {
        use super::with_verbatim_out_dir;

        let source = std::fs::canonicalize("src").expect("the package has a source directory");

        let arguments = ["--crate-name", "probe", "--out-dir", "src", "--out-dir=src"]
            .map(OsString::from)
            .to_vec();

        let mut joined = OsString::from("--out-dir=");

        joined.push(&source);

        assert!(source.to_string_lossy().starts_with(r"\\?\"));

        assert_eq!(
            with_verbatim_out_dir(&arguments),
            [
                OsString::from("--crate-name"),
                OsString::from("probe"),
                OsString::from("--out-dir"),
                source.into_os_string(),
                joined,
            ]
        );

        let missing = ["--out-dir", "missing"].map(OsString::from).to_vec();

        assert_eq!(with_verbatim_out_dir(&missing), missing);
    }

    #[test]
    fn checkout_roots_select_stable_ports_regardless_of_case() {
        assert_eq!(port(Path::new("C:/work/bray")), port(Path::new("c:/WORK/bray")));

        assert_ne!(
            port(Path::new("C:/work/bray")),
            port(Path::new("C:/work/bray/.claude/worktrees/other"))
        );
    }
}
