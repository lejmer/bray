use std::path::Path;

use bray_project::{ProjectGraph, load_standard_library_project_graph};
use bray_symbols::PackageIdentity;
use bray_target::NativeTarget;

use super::api::audit_api;
use super::outcome_cases::OUTCOME_CASES;
use super::outcomes::audit_outcomes;
use super::workspace::{PACKAGE_IDENTITY, copy_standard_library_workspace};
use crate::standard_library::command::BuildError;
use crate::standard_library::test_catalog::SourceTestInventory;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::standard_library) enum TestPart {
    Unicode,
    ProviderRetention,
    Interoperability,
    Api,
    Outcomes,
}

impl TestPart {
    pub(in crate::standard_library) fn parse(value: &str) -> Option<Self> {
        match value {
            "unicode" => Some(Self::Unicode),
            "provider-retention" => Some(Self::ProviderRetention),
            "interoperability" => Some(Self::Interoperability),
            "api" => Some(Self::Api),
            "outcomes" => Some(Self::Outcomes),
            _ => None,
        }
    }
}

pub(in crate::standard_library) fn test(parts: &[TestPart], profile_output: Option<&Path>) -> Result<(), BuildError> {
    let root = xtask::workspace::root().map_err(BuildError::Workspace)?;

    let target = NativeTarget::current()
        .ok_or_else(|| BuildError::conformance("native", "the compiler host is not supported"))?;

    println!("Native standard-library execution target: {}", target.as_str());

    for unavailable in NativeTarget::ALL.into_iter().filter(|other| *other != target) {
        println!(
            "  execution unavailable in this run for {}, requires a matching native host",
            unavailable.as_str()
        );
    }

    crate::native_toolchain::build_compiler(&root).map_err(|error| BuildError::conformance("native", error))?;

    let temporary_directory =
        xtask::workspace::test_directory("bray-standard-library-native-").map_err(BuildError::TemporaryDirectory)?;

    let result = test_in(&root, temporary_directory.path(), target, parts, profile_output);

    crate::native_toolchain::retain_failed_artifacts(temporary_directory, result)
}

fn test_in(
    root: &Path,
    directory: &Path,
    target: NativeTarget,
    parts: &[TestPart],
    profile_output: Option<&Path>,
) -> Result<(), BuildError> {
    let (runtime_package, standard_library) = crate::native_toolchain::prepare_bundles(root, target)
        .map_err(|error| BuildError::conformance("native runtime", error))?;

    let runtime = runtime_package.metadata;

    let toolchain = directory.join("toolchain");

    xtask::progress::run("Assembling the native test toolchain", || {
        crate::native_toolchain::assemble_from_bundles(target, &runtime, &standard_library, &toolchain)
    })
    .map_err(|error| BuildError::conformance("native toolchain", error))?;

    if selected(parts, TestPart::Unicode) {
        xtask::progress::run("Auditing Unicode classification", || {
            super::super::unicode::audit(root, directory, &toolchain, &runtime, target)
        })?;
    }

    if selected(parts, TestPart::ProviderRetention) {
        xtask::progress::run("Auditing native provider retention", || {
            super::super::provider_retention::audit(root, directory, &toolchain, target)
        })?;
    }

    if selected(parts, TestPart::Interoperability) {
        xtask::progress::run("Auditing native interoperability", || {
            super::super::interoperability::audit(root, directory, &toolchain, &runtime, target)
        })?;
    }

    if selected(parts, TestPart::Api) {
        xtask::progress::run("Testing platform provider overrides", || {
            super::super::provider_override::audit(root, directory, &toolchain, &runtime, target)
        })?;
    }

    if selected(parts, TestPart::Api) || selected(parts, TestPart::Outcomes) {
        let workspace = directory.join("workspace");

        xtask::progress::run("Preparing the standard library test workspace", || {
            copy_standard_library_workspace(root, &workspace)
        })?;

        let graph = load_standard_library_project_graph(&root.join("standard-library")).map_err(|error| {
            BuildError::conformance("native test sources", format!("could not load source graph: {error:?}"))
        })?;

        if selected(parts, TestPart::Api) {
            xtask::progress::run("Running native standard library API test plans", || {
                audit_api(root, &workspace, &toolchain, target, profile_output, &graph)
            })?;
        }

        if selected(parts, TestPart::Outcomes) {
            xtask::progress::run(
                &format!("Checking native test outcomes ({} cases)", OUTCOME_CASES.len()),
                || audit_outcomes(root, &workspace, &toolchain, target, profile_output, &graph),
            )?;
        }
    }

    Ok(())
}

fn selected(parts: &[TestPart], part: TestPart) -> bool {
    parts.is_empty() || parts.contains(&part)
}

pub(super) fn source_inventory(
    root: &Path,
    graph: &ProjectGraph,
    name: &str,
    target: NativeTarget,
) -> Result<SourceTestInventory, BuildError> {
    let package = PackageIdentity::try_new(PACKAGE_IDENTITY).expect("standard library package identity is valid");

    let product = graph
        .package(&package)
        .and_then(|package| package.products().iter().find(|product| product.identity().name() == name))
        .ok_or_else(|| {
            BuildError::conformance("native test sources", format!("missing standard library product {name}"))
        })?;

    SourceTestInventory::load(&root.join("standard-library"), product, target)
}
