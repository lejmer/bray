use std::path::Path;

use bray_target::NativeTarget;

use super::model::{PeerLanguage, RuntimeLinkage, WorkloadCategory};

const HELLO_WORLD: &str = "hello_world";

/// The percentage by which the Bray hello world may exceed its Rust peer. Peer sizes move by
/// several hundred bytes between Rust releases, so the bound keeps Bray competitive without
/// failing on that noise.
const HELLO_WORLD_ALLOWANCE_PERCENT: u64 = 5;

/// The percentage by which any other Bray executable may exceed its smallest comparable peer.
const WORKLOAD_ALLOWANCE_PERCENT: u64 = 25;

/// Workloads whose C++ peers use little more than the C library, so only their Rust peers do comparable work.
const RUST_COMPARED_WORKLOADS: [&str; 5] = [
    "file_output",
    "format_writer",
    "monotonic_clock",
    "process_context",
    "text_characters",
];

/// The Bray source of the size-bounded hello world, shared with the repository example.
pub(crate) const HELLO_WORLD_SOURCE: &str = include_str!("../../../../examples/hello_world/src/main.bray");

/// Fails when the Bray executable of a workload exceeds its smallest comparable peer by more than the allowance.
///
/// Concurrent workloads have no bound, because their Bray executables contain the task scheduler. A C++ peer that loads
/// its application runtime dynamically does not contain that runtime, so its size is not comparable.
pub(in crate::performance) fn validate_size_bound(
    workload: &str,
    category: WorkloadCategory,
    linkage: RuntimeLinkage,
    bray: u64,
    rust: u64,
    cpp: u64,
) -> Result<(), String> {
    if category == WorkloadCategory::Concurrent {
        return Ok(());
    }

    if workload == HELLO_WORLD {
        return validate_peer_size(bray, PeerLanguage::Rust, rust, HELLO_WORLD_ALLOWANCE_PERCENT);
    }

    let compares_cpp =
        linkage == RuntimeLinkage::StaticApplicationRuntime && !RUST_COMPARED_WORKLOADS.contains(&workload);

    let (language, peer) = if compares_cpp && cpp < rust {
        (PeerLanguage::Cpp, cpp)
    } else {
        (PeerLanguage::Rust, rust)
    };

    validate_peer_size(bray, language, peer, WORKLOAD_ALLOWANCE_PERCENT)
}

fn validate_peer_size(bray: u64, language: PeerLanguage, peer: u64, allowance_percent: u64) -> Result<(), String> {
    let limit = peer.saturating_add(peer * allowance_percent / 100);

    if bray > limit {
        return Err(format!(
            "the Bray executable is {bray} bytes, more than {allowance_percent}% larger than the {peer}-byte {language:?} peer (limit {limit} bytes)"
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
    let rust_executable = super::peer::build_rust_executable(root, output, target, HELLO_WORLD)?;

    let bray = file_bytes(bray_executable)?;
    let rust = file_bytes(&rust_executable)?;

    println!("hello_world_size bray_bytes={bray} rust_bytes={rust}");

    validate_peer_size(bray, PeerLanguage::Rust, rust, HELLO_WORLD_ALLOWANCE_PERCENT)
}

fn file_bytes(path: &Path) -> Result<u64, String> {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("could not read {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::validate_size_bound;
    use crate::performance::model::{RuntimeLinkage, WorkloadCategory};

    const STATIC: RuntimeLinkage = RuntimeLinkage::StaticApplicationRuntime;
    const DYNAMIC: RuntimeLinkage = RuntimeLinkage::DynamicApplicationRuntime;

    #[test]
    fn hello_world_may_exceed_its_rust_peer_by_at_most_five_percent() {
        let validate = |bray, rust| validate_size_bound("hello_world", WorkloadCategory::Small, STATIC, bray, rust, 1);

        assert_eq!(validate(79, 80), Ok(()));
        assert_eq!(validate(84, 80), Ok(()));
        assert_eq!(validate(130_560, 130_048), Ok(()));

        assert_eq!(
            validate(85, 80),
            Err(
                "the Bray executable is 85 bytes, more than 5% larger than the 80-byte Rust peer (limit 84 bytes)"
                    .to_owned()
            )
        );
    }

    #[test]
    fn workloads_are_bounded_by_their_smallest_comparable_peer() {
        let validate = |workload, linkage, bray, rust, cpp| {
            validate_size_bound(workload, WorkloadCategory::Formatting, linkage, bray, rust, cpp)
        };

        assert_eq!(validate("format_numbers", STATIC, 100, 400, 80), Ok(()));
        assert_eq!(validate("format_numbers", STATIC, 100, 80, 400), Ok(()));

        assert_eq!(
            validate("format_numbers", STATIC, 101, 400, 80),
            Err(
                "the Bray executable is 101 bytes, more than 25% larger than the 80-byte Cpp peer (limit 100 bytes)"
                    .to_owned()
            )
        );

        // These C++ peers are not comparable, so the Rust peer sets the limit.
        assert_eq!(validate("format_numbers", DYNAMIC, 500, 400, 80), Ok(()));
        assert_eq!(validate("format_writer", STATIC, 500, 400, 80), Ok(()));

        assert!(validate("format_numbers", DYNAMIC, 501, 400, 80).is_err());
        assert!(validate("format_writer", STATIC, 501, 400, 80).is_err());
    }

    #[test]
    fn concurrent_workloads_have_no_size_bound() {
        assert_eq!(
            validate_size_bound("async_output", WorkloadCategory::Concurrent, STATIC, 500, 80, 80),
            Ok(())
        );
    }
}
