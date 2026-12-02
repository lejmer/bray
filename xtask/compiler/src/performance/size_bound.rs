use std::path::Path;

use bray_target::NativeTarget;

/// The workload whose release executable must stay within the size allowance of its Rust peer.
pub(in crate::performance) const RUST_SIZE_BOUNDED_WORKLOAD: &str = "hello_world";

/// The percentage by which a Bray executable may exceed its Rust peer. Peer sizes move by
/// several hundred bytes between Rust releases, so the bound keeps Bray competitive without
/// failing on that noise.
const RUST_SIZE_ALLOWANCE_PERCENT: u64 = 5;

/// The Bray source of the size-bounded hello world, shared with the repository example.
pub(crate) const HELLO_WORLD_SOURCE: &str =
    include_str!("../../../../examples/hello_world/src/main.bray");

/// Fails when a Bray executable exceeds the Rust peer of the same program by more than the allowance.
pub(in crate::performance) fn validate_rust_size_bound(bray: u64, rust: u64) -> Result<(), String> {
    let limit = rust.saturating_add(rust * RUST_SIZE_ALLOWANCE_PERCENT / 100);

    if bray > limit {
        return Err(format!(
            "the Bray executable is {bray} bytes, more than {RUST_SIZE_ALLOWANCE_PERCENT}% larger than the {rust}-byte Rust peer (limit {limit} bytes)"
        ));
    }

    Ok(())
}

/// Builds the Rust hello world peer and fails when the Bray release executable exceeds its size bound.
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

    println!("hello_world_size bray_bytes={bray} rust_bytes={rust}");

    validate_rust_size_bound(bray, rust)
}

fn file_bytes(path: &Path) -> Result<u64, String> {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("could not read {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::validate_rust_size_bound;

    #[test]
    fn bray_executable_may_exceed_its_rust_peer_by_at_most_five_percent() {
        assert_eq!(validate_rust_size_bound(79, 80), Ok(()));
        assert_eq!(validate_rust_size_bound(84, 80), Ok(()));
        assert_eq!(validate_rust_size_bound(130_560, 130_048), Ok(()));

        assert_eq!(
            validate_rust_size_bound(85, 80),
            Err(
                "the Bray executable is 85 bytes, more than 5% larger than the 80-byte Rust peer (limit 84 bytes)"
                    .to_owned()
            )
        );
    }
}
