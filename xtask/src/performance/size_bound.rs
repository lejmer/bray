use std::path::Path;

use bray_target::{NativeTarget, ObjectFormat};

/// The workload whose release executable may not be larger than its Rust peer's.
pub(in crate::performance) const RUST_SIZE_BOUNDED_WORKLOAD: &str = "hello_world";

/// The Bray source of the size-bounded hello world, shared with the repository example.
pub(crate) const HELLO_WORLD_SOURCE: &str =
    include_str!("../../../examples/hello_world/src/main.bray");

/// Returns whether the target's release hello world must not be larger than its Rust peer.
/// Windows stays unguarded until its hello world fits within the Rust 1.97 peer (BRA-733).
pub(in crate::performance) fn guards_rust_size(target: NativeTarget) -> bool {
    target.object_format() == ObjectFormat::Elf
}

/// Fails when a Bray executable is larger than the Rust peer of the same program.
pub(in crate::performance) fn validate_rust_size_bound(bray: u64, rust: u64) -> Result<(), String> {
    if bray > rust {
        return Err(format!(
            "the Bray executable is {bray} bytes, larger than the {rust}-byte Rust peer"
        ));
    }

    Ok(())
}

/// Builds the Rust hello world peer and fails on a guarded target when the Bray release executable is larger.
pub(crate) fn guard_hello_world_size(
    root: &Path,
    target: NativeTarget,
    bray_executable: &Path,
    output: &Path,
) -> Result<(), String> {
    let rust_executable =
        super::peer::build_rust_executable(root, output, target, RUST_SIZE_BOUNDED_WORKLOAD)?;

    let bray = file_bytes(bray_executable)?;
    let rust = file_bytes(&rust_executable)?;

    let guarded = guards_rust_size(target);

    println!("hello_world_size bray_bytes={bray} rust_bytes={rust} guarded={guarded}");

    if guarded {
        validate_rust_size_bound(bray, rust)
    } else {
        Ok(())
    }
}

fn file_bytes(path: &Path) -> Result<u64, String> {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("could not read {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use bray_target::NativeTarget;

    use super::{guards_rust_size, validate_rust_size_bound};

    #[test]
    fn bray_executable_may_match_but_not_exceed_its_rust_peer() {
        assert_eq!(validate_rust_size_bound(80, 80), Ok(()));
        assert_eq!(validate_rust_size_bound(79, 80), Ok(()));

        assert_eq!(
            validate_rust_size_bound(81, 80),
            Err("the Bray executable is 81 bytes, larger than the 80-byte Rust peer".to_owned())
        );
    }

    #[test]
    fn linux_targets_are_guarded_and_windows_waits_for_its_size_fix() {
        assert!(guards_rust_size(NativeTarget::X86_64LinuxGnu));
        assert!(guards_rust_size(NativeTarget::Aarch64LinuxGnu));
        assert!(!guards_rust_size(NativeTarget::X86_64WindowsMsvc));
    }
}
