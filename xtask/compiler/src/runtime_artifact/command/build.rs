use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::error::CommandError;
use super::metadata::metadata;
use super::package::{
    BuiltComponent, BuiltSupportComponent, METADATA_FILE_NAME, Package, RuntimeArchiveKind, archive_file_name, package,
};
use crate::bundle::DirectoryPublication;
use bray_driver::DriverInspectionArtifact;
use bray_runtime_interface::RuntimeNativeIndexMetadata;
use bray_symbols::NativeLinkRequirement;
use bray_target::NativeTarget;
use xtask::workspace;

pub(crate) fn readiness_directory(root: &Path, target: NativeTarget) -> PathBuf {
    workspace::cargo_target(root)
        .join("release")
        .join("lib")
        .join("bray")
        .join("runtime")
        .join(target.as_str())
}

pub(crate) fn build_for_readiness(target: NativeTarget, output: &Path) -> Result<Package, String> {
    build(target, output, "release", &[]).map_err(|error| error.to_string())
}

pub(super) fn build(
    target: NativeTarget,
    output: &Path,
    profile: &str,
    inspections: &[DriverInspectionArtifact],
) -> Result<Package, CommandError> {
    DirectoryPublication::recover(output).map_err(CommandError::Publication)?;

    let root = workspace::root().map_err(CommandError::Workspace)?;

    let sources = crate::input_identity::WorkspaceSources::load(&root).map_err(CommandError::InputIdentity)?;

    let standard_library_source = root.join("standard-library");

    let standard_library_input = crate::input_identity::input_digest(
        &root,
        &[target],
        crate::input_identity::Component::StandardLibrary,
        &[],
        &[&standard_library_source],
        &sources,
    )
    .map_err(CommandError::InputIdentity)?;

    let input = crate::input_identity::input_digest(
        &root,
        &[target],
        crate::input_identity::Component::Runtime,
        &[profile, &standard_library_input],
        &[],
        &sources,
    )
    .map_err(CommandError::InputIdentity)?;

    let existing_package = package(output, target);

    let expected_archives = existing_package
        .components
        .iter()
        .map(|component| component.archive.clone())
        .collect::<Vec<_>>();

    let existing_identity = super::super::bootstrap::cache_identity(&root, target, output, &input, &expected_archives)
        .map_err(CommandError::Bootstrap)?;

    // Inspection files come from code generation, so an inspected build never reuses archives.
    if inspections.is_empty()
        && let Some(identity) = existing_identity
        && super::super::reuse::current(output, &existing_package.metadata, &identity)
            .map_err(CommandError::InputIdentity)?
    {
        xtask::progress::message("Reusing native runtime artifacts");

        return Ok(existing_package);
    }

    let publication =
        DirectoryPublication::begin(output, "bray-runtime-artifact-").map_err(CommandError::Publication)?;

    let producer = bray_native_artifact::NativeContentDigest::from_hex(&input)
        .expect("computed runtime input identity must be a SHA-256 digest");

    build_contents(target, publication.contents(), profile, producer, inspections)?;

    let archives = package(publication.contents(), target)
        .components
        .into_iter()
        .map(|component| component.archive)
        .collect::<Vec<_>>();

    let identity = super::super::bootstrap::cache_identity(&root, target, publication.contents(), &input, &archives)
        .map_err(CommandError::Bootstrap)?
        .ok_or_else(|| CommandError::Bootstrap("bootstrap artifacts are missing".to_owned()))?;

    crate::input_identity::write_digest(publication.contents(), &identity).map_err(CommandError::InputIdentity)?;

    let output = publication.publish().map_err(CommandError::Publication)?;

    Ok(package(&output, target))
}

fn build_contents(
    target: NativeTarget,
    output: &Path,
    profile: &str,
    producer: bray_native_artifact::NativeContentDigest,
    inspections: &[DriverInspectionArtifact],
) -> Result<(), CommandError> {
    let root = workspace::root().map_err(CommandError::Workspace)?;

    xtask::progress::run("Auditing runtime dependency boundaries", || {
        audit_dependency_boundaries(&root)?;

        super::super::contract::validate(&root).map_err(CommandError::RoleContract)
    })?;

    let mut partitioner = super::super::partition::RuntimeArchivePartitioner::new(target)?;
    let mut native_links = BTreeMap::<RuntimeArchiveKind, Vec<NativeLinkRequirement>>::new();
    let metadata_path = output.join(METADATA_FILE_NAME);

    let archive_count = RuntimeArchiveKind::OWNING.len();

    for (index, kind) in RuntimeArchiveKind::OWNING.into_iter().enumerate() {
        xtask::progress::item(
            index.saturating_add(1),
            archive_count,
            &format!("Building the {kind:?} runtime archive"),
        );

        let (crate_name, features, member_prefix) = match kind {
            RuntimeArchiveKind::Host => ("bray-runtime-adapter", &["host"][..], "bray_runtime_adapter-"),
            RuntimeArchiveKind::Callback => ("bray-runtime-adapter", &["callback"][..], "bray_runtime_adapter-"),
            RuntimeArchiveKind::Scheduler => ("bray-runtime-adapter", &["scheduler"][..], "bray_runtime_adapter-"),
            RuntimeArchiveKind::Cancellation => {
                ("bray-runtime-adapter", &["cancellation"][..], "bray_runtime_adapter-")
            }
            RuntimeArchiveKind::Event => ("bray-runtime-adapter", &["event"][..], "bray_runtime_adapter-"),
            RuntimeArchiveKind::TestHost => ("bray-runtime-adapter", &["test-host"][..], "bray_runtime_adapter-"),
            RuntimeArchiveKind::Observation | RuntimeArchiveKind::Bootstrap => {
                unreachable!("support archives are derived from component owners")
            }
        };

        let built = crate::native_archive::build_rust_static_library(&root, target, crate_name, profile, features)
            .map_err(CommandError::NativeArchive)?;

        partitioner.add(kind, built.archive(), member_prefix, kind == RuntimeArchiveKind::TestHost)?;

        native_links.insert(kind, built.native_links().to_vec());
    }

    let support = xtask::progress::run("Partitioning runtime archives", || partitioner.write(target, output))?;

    xtask::progress::run("Building the trusted Bray runtime archives", || {
        super::super::bootstrap::build_runtime_components(
            &root,
            target,
            &output.join(archive_file_name(target, RuntimeArchiveKind::Bootstrap)),
            &output.join(archive_file_name(target, RuntimeArchiveKind::Observation)),
            inspections,
        )
        .map_err(CommandError::Bootstrap)
    })?;

    native_links.insert(
        RuntimeArchiveKind::Bootstrap,
        crate::standard_library::native_links(&target.identity()).map_err(CommandError::Bootstrap)?,
    );

    let components = RuntimeArchiveKind::ALL
        .into_iter()
        .map(|kind| {
            let archive = output.join(archive_file_name(target, kind));

            BuiltComponent {
                kind,
                native_links: native_links.remove(&kind).unwrap_or_default(),
                archive,
            }
        })
        .collect::<Vec<_>>();

    let support = support
        .into_iter()
        .map(|support| BuiltSupportComponent { owners: support.owners, archive: support.archive })
        .collect::<Vec<_>>();

    xtask::progress::run("Validating runtime archive exports", || {
        super::super::archive::validate(&root, &package(output, target), target)
    })?;

    let native_indexes = xtask::progress::run("Publishing runtime native indexes", || {
        super::super::native_index::publish(target, output, producer, &components, &support)
    })?;

    let metadata_value = metadata(
        target,
        native_indexes.into_iter().map(|index| {
            RuntimeNativeIndexMetadata::try_new(index.purpose, index.file_name, index.digest)
                .expect("published runtime native index has a valid file name")
        }),
    )
    .map_err(|_| CommandError::MetadataContract)?;

    let bytes = metadata_value.encode_json().map_err(|_| CommandError::MetadataEncoding)?;

    fs::write(&metadata_path, bytes).map_err(|error| CommandError::write(&metadata_path, error))?;

    Ok(())
}

fn audit_dependency_boundaries(root: &Path) -> Result<(), CommandError> {
    crate::dependency_audit::require_no_normal_dependencies(root, "bray-runtime-abi")
        .map_err(CommandError::DependencyAudit)?;

    crate::dependency_audit::require_absent_normal_dependencies(
        root,
        "bray-runtime",
        &[
            "blake3",
            "bray-base",
            "bray-compiler-known",
            "bray-declarations",
            "bray-diagnostics",
            "bray-runtime-interface",
            "bray-source",
            "bray-symbols",
            "bray-syntax",
            "bray-target",
            "bray-test-protocol",
            "serde",
            "serde_json",
            "sha2",
            "tempfile",
        ],
    )
    .map_err(CommandError::DependencyAudit)
}
