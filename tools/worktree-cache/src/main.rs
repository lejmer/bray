//! A `rustc` wrapper that shares one `sccache` cache between checkouts at different paths.
//!
//! `sccache` reuses a compilation only when its absolute paths match, unless its server strips a
//! base directory. The server reads that directory once at startup, so each checkout gets its own
//! server, on a port derived from the checkout root, while all servers share one cache directory.
//! Cargo runs `rustc` from the workspace root, so the nearest ancestor with a `.git` entry is the
//! checkout. Registry crates compile outside any checkout at the same path everywhere and use the
//! default server.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The first port of the range that checkout servers use.
const FIRST_PORT: u16 = 42_000;

/// The number of ports in that range.
const PORTS: u16 = 8_000;

fn main() -> ExitCode {
    let arguments = env::args_os().skip(1).collect::<Vec<_>>();
    let mut command = Command::new("sccache");

    command.args(&arguments);

    // sccache cannot cache proc-macros, and their dependents hash the linked library. The MSVC
    // linker otherwise writes a timestamp and the absolute PDB path into it, so each checkout
    // would produce a different library and miss every dependent crate.
    if cfg!(target_env = "msvc") && is_proc_macro(&arguments) {
        command.args(["-C", "link-arg=/Brepro", "-C", "link-arg=/PDBALTPATH:%_PDB%"]);
    }

    if let Some(root) = env::current_dir().ok().as_deref().and_then(checkout_root) {
        command
            .env("SCCACHE_BASEDIRS", &root)
            .env("SCCACHE_SERVER_PORT", port(&root).to_string());
    }

    match command.status() {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from),
        Err(error) => {
            eprintln!("bray-worktree-cache: could not run sccache: {error}");

            ExitCode::FAILURE
        }
    }
}

/// Whether the wrapped `rustc` invocation builds a proc-macro library.
fn is_proc_macro(arguments: &[std::ffi::OsString]) -> bool {
    arguments
        .windows(2)
        .any(|pair| pair[0] == "--crate-type" && pair[1] == "proc-macro")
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
    let hash = key
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });

    FIRST_PORT + u16::try_from(hash % u64::from(PORTS)).expect("the port offset fits the range")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::port;

    #[test]
    fn checkout_roots_select_stable_ports_regardless_of_case() {
        assert_eq!(port(Path::new("C:/work/bray")), port(Path::new("c:/WORK/bray")));

        assert_ne!(
            port(Path::new("C:/work/bray")),
            port(Path::new("C:/work/bray/.claude/worktrees/other"))
        );
    }
}
