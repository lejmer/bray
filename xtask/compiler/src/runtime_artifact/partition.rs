use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use bray_native_artifact::{
    NativeArtifactIndex, NativeCoRetentionGroup, NativeContentDigest, NativeUnit, NativeUnitKind, NativeUnitResolver,
    NativeUnitSummary, scan_object_unit_summary,
};
use bray_target::NativeTarget;
use sha2::{Digest, Sha256};

use super::command::{CommandError, RuntimeArchiveKind};

/// The names of the objects that the adapter crate itself compiles to.
const ADAPTER_MEMBER_PREFIX: &str = "bray_runtime_adapter-";

/// Splits the Rust static library of the test host into the archive with its exports and one with the members that they
/// reach, and returns the second one. Members that nothing reaches are left out.
pub(super) fn partition_test_host(
    target: NativeTarget,
    archive: &Path,
    output: &Path,
) -> Result<PathBuf, CommandError> {
    let tool = bray_tooling::llvm_tool_path(bray_diagnostics::DiagnosticLlvmToolRole::Archiver)
        .map_err(CommandError::RuntimePartitionToolUnavailable)?;

    let mut member_bytes = BTreeMap::new();
    let mut units = Vec::new();
    let mut owned = BTreeSet::new();

    for member in extract_members(&tool, archive)? {
        let digest = NativeContentDigest::new(Sha256::digest(&member.bytes).into());

        let is_owned = Path::new(&member.name)
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(CommandError::RuntimePartitionFailed)?
            .starts_with(ADAPTER_MEMBER_PREFIX);

        let summary = scan_object_unit_summary(&member.bytes).unwrap_or(NativeUnitSummary::opaque([]));

        units.push(NativeUnit::new(digest, NativeUnitKind::Object, summary, []));
        member_bytes.insert(digest, member.bytes);

        if is_owned {
            owned.insert(digest);
        }
    }

    if owned.is_empty() {
        return Err(CommandError::RuntimePartitionMissingOwner(RuntimeArchiveKind::TestHost));
    }

    let producer =
        NativeContentDigest::new(bray_base::sha256_file(archive).map_err(|error| CommandError::read(archive, error))?);

    // An opaque member may reference any sibling, including assembly that has an
    // exact summary. Keep that physical archive indivisible during partitioning.
    let groups = units
        .iter()
        .any(|unit| matches!(unit.summary(), NativeUnitSummary::Opaque { .. }))
        .then(|| NativeCoRetentionGroup::try_new(units.iter().map(NativeUnit::digest)))
        .flatten();

    let index =
        NativeArtifactIndex::try_new(target, producer, units, groups).map_err(CommandError::RuntimePartitionIndex)?;

    let reachable = NativeUnitResolver::new([index])
        .select_seeded(
            [],
            owned
                .iter()
                .map(|&digest| bray_native_artifact::NativeUnitLocation { artifact: 0, digest }),
        )
        .map_err(CommandError::RuntimePartitionResolution)?;

    let reached = reachable.units().iter().map(|unit| unit.digest).collect::<BTreeSet<_>>();

    member_bytes.retain(|digest, _| reached.contains(digest));

    let (exports, support): (BTreeMap<_, _>, BTreeMap<_, _>) =
        member_bytes.into_iter().partition(|(digest, _)| owned.contains(digest));

    let write = |archive: &Path, members: BTreeMap<_, Vec<u8>>| {
        let bytes = crate::native_archive::archive_bytes(&tool, &members.into_values().collect::<Vec<_>>(), "o")
            .map_err(CommandError::RuntimePartitionTool)?;

        fs::write(archive, bytes).map_err(|error| CommandError::write(archive, error))
    };

    write(
        &output.join(super::command::archive_file_name(target, RuntimeArchiveKind::TestHost)),
        exports,
    )?;

    let support_archive = output.join(support_archive_file_name(target));

    write(&support_archive, support)?;

    Ok(support_archive)
}

fn support_archive_file_name(target: NativeTarget) -> String {
    bray_target::TargetOutputName::for_native(target.object_format(), bray_target::TargetOutputKind::StaticLibrary)
        .file_name("bray_runtime_support_test_host")
        .unwrap_or_else(|| panic!("runtime support identity must form a native archive name"))
}

pub(super) struct ArchiveMember {
    pub(super) name: String,
    pub(super) bytes: Vec<u8>,
}

pub(super) fn extract_members(tool: &Path, archive: &Path) -> Result<Vec<ArchiveMember>, CommandError> {
    let listing = Command::new(tool)
        .arg("t")
        .arg(archive)
        .output()
        .map_err(CommandError::RuntimePartitionTool)?;

    if !listing.status.success() {
        return Err(CommandError::RuntimePartitionFailed);
    }

    let names = String::from_utf8(listing.stdout)
        .map_err(|error| CommandError::NonUtf8ArchiveListing(error.utf8_error()))?
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();

    let directory =
        xtask::workspace::scratch_directory("bray-runtime-members-").map_err(CommandError::TemporaryDirectory)?;

    let extraction = Command::new(tool)
        .current_dir(directory.path())
        .arg("x")
        .arg(archive)
        .output()
        .map_err(CommandError::RuntimePartitionTool)?;

    if !extraction.status.success() {
        return Err(CommandError::RuntimePartitionFailed);
    }

    let mut seen = BTreeSet::new();
    let mut members = Vec::with_capacity(names.len());

    for name in names {
        let file_name = Path::new(&name).file_name().ok_or(CommandError::RuntimePartitionFailed)?;

        if !seen.insert(file_name.to_owned()) {
            continue;
        }

        let path = directory.path().join(file_name);
        let bytes = fs::read(&path).map_err(|error| CommandError::read(&path, error))?;

        members.push(ArchiveMember { name, bytes });
    }

    Ok(members)
}
