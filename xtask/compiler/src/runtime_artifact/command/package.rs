use std::fs;
use std::path::{Path, PathBuf};

use super::error::CommandError;
use super::metadata::runtime_role_archive;
use bray_runtime_interface::{PlatformServiceRole, RuntimeAbiRole};
use bray_symbols::NativeLinkRequirement;
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

pub(in crate::runtime_artifact) const METADATA_FILE_NAME: &str = "bray-runtime.brayrt";

pub(super) fn package(output: &Path, target: NativeTarget) -> Result<Package, CommandError> {
    let mut components = RuntimeArchiveKind::ALL
        .into_iter()
        .map(|kind| PackageComponent {
            kind: Some(kind),
            archive: output.join(archive_file_name(target, kind)),
        })
        .collect::<Vec<_>>();

    let entries = match fs::read_dir(output) {
        Ok(entries) => entries
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| CommandError::read(output, error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(CommandError::read(output, error)),
    };

    for entry in entries {
        let path = entry.path();

        if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            name.starts_with("bray_runtime_support_") || name.starts_with("libbray_runtime_support_")
        }) {
            components.push(PackageComponent { kind: None, archive: path });
        }
    }

    components.sort_by(|left, right| left.archive.cmp(&right.archive));

    Ok(Package {
        metadata: output.join(METADATA_FILE_NAME),
        components,
        native_links: Vec::new(),
    })
}

pub(in crate::runtime_artifact) fn archive_file_name(target: NativeTarget, kind: RuntimeArchiveKind) -> String {
    let name = TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary)
        .file_name(kind.archive_stem());

    let Some(name) = name else {
        panic!("fixed runtime archive stems must form valid native output names")
    };

    name
}

pub(crate) struct Package {
    pub(crate) metadata: PathBuf,
    pub(in crate::runtime_artifact) components: Vec<PackageComponent>,
    pub(in crate::runtime_artifact) native_links: Vec<NativeLinkRequirement>,
}

pub(in crate::runtime_artifact) struct PackageComponent {
    pub(in crate::runtime_artifact) kind: Option<RuntimeArchiveKind>,
    pub(in crate::runtime_artifact) archive: PathBuf,
}

pub(in crate::runtime_artifact) struct BuiltComponent {
    pub(in crate::runtime_artifact) kind: RuntimeArchiveKind,
    pub(in crate::runtime_artifact) archive: PathBuf,
    pub(in crate::runtime_artifact) native_links: Vec<NativeLinkRequirement>,
}

pub(in crate::runtime_artifact) struct BuiltSupportComponent {
    pub(in crate::runtime_artifact) owners: std::collections::BTreeSet<RuntimeArchiveKind>,
    pub(in crate::runtime_artifact) archive: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::runtime_artifact) enum RuntimeArchiveKind {
    Observation,
    Bootstrap,
    Host,
    Callback,
    Scheduler,
    Cancellation,
    Event,
    TestHost,
}

impl RuntimeArchiveKind {
    pub(in crate::runtime_artifact) const ALL: [Self; 8] = [
        Self::Observation,
        Self::Bootstrap,
        Self::Host,
        Self::Callback,
        Self::Scheduler,
        Self::Cancellation,
        Self::Event,
        Self::TestHost,
    ];

    pub(super) const OWNING: [Self; 6] = [
        Self::Host,
        Self::Callback,
        Self::Scheduler,
        Self::Cancellation,
        Self::Event,
        Self::TestHost,
    ];

    pub(in crate::runtime_artifact) const fn archive_stem(self) -> &'static str {
        match self {
            Self::Observation => "bray_runtime_observation",
            Self::Bootstrap => "bray_runtime_bootstrap",
            Self::Host => "bray_runtime_host",
            Self::Callback => "bray_runtime_callback",
            Self::Scheduler => "bray_runtime_scheduler",
            Self::Cancellation => "bray_runtime_cancellation",
            Self::Event => "bray_runtime_event",
            Self::TestHost => "bray_runtime_test_host",
        }
    }

    pub(in crate::runtime_artifact) const fn component_name(self) -> &'static str {
        match self {
            Self::Observation => "observation",
            Self::Bootstrap => "bootstrap",
            Self::Host => "host",
            Self::Callback => "callback",
            Self::Scheduler => "scheduler",
            Self::Cancellation => "cancellation",
            Self::Event => "event",
            Self::TestHost => "test_host",
        }
    }

    pub(in crate::runtime_artifact) fn runtime_roles(self) -> impl Iterator<Item = RuntimeAbiRole> {
        RuntimeAbiRole::ALL.into_iter().filter(move |role| {
            if role.native_symbol().is_none() {
                return false;
            }

            if let Some(source) = role.source_artifact() {
                return match source {
                    bray_runtime_interface::RuntimeRoleArtifact::Bootstrap => self == Self::Bootstrap,
                    bray_runtime_interface::RuntimeRoleArtifact::Observation => self == Self::Observation,
                    _ => unreachable!("runtime source role has a non-source artifact"),
                };
            }

            self == Self::TestHost || runtime_role_archive(*role) == Some(self)
        })
    }

    pub(in crate::runtime_artifact) fn platform_services(self) -> impl Iterator<Item = PlatformServiceRole> {
        PlatformServiceRole::ALL.iter().copied().filter(move |role| match self {
            Self::TestHost => role.family() == bray_runtime_interface::PlatformServiceFamily::StandardStreams,
            Self::Bootstrap => role.bootstrap_declaration().is_some(),
            Self::Observation | Self::Host | Self::Callback | Self::Scheduler | Self::Cancellation | Self::Event => {
                false
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use bray_target::NativeTarget;

    use super::{RuntimeArchiveKind, archive_file_name};

    #[test]
    fn archive_names_follow_native_target_conventions() {
        assert_eq!(
            archive_file_name(NativeTarget::X86_64WindowsMsvc, RuntimeArchiveKind::Observation),
            "bray_runtime_observation.lib"
        );

        assert_eq!(
            archive_file_name(NativeTarget::Aarch64WindowsMsvc, RuntimeArchiveKind::TestHost),
            "bray_runtime_test_host.lib"
        );

        assert_eq!(
            archive_file_name(NativeTarget::X86_64LinuxGnu, RuntimeArchiveKind::Host),
            "libbray_runtime_host.a"
        );

        assert_eq!(
            archive_file_name(NativeTarget::Aarch64LinuxGnu, RuntimeArchiveKind::Callback),
            "libbray_runtime_callback.a"
        );

        assert_eq!(
            archive_file_name(NativeTarget::Aarch64LinuxGnu, RuntimeArchiveKind::Observation),
            "libbray_runtime_observation.a"
        );

        assert_eq!(
            archive_file_name(NativeTarget::X86_64MacOs, RuntimeArchiveKind::Scheduler),
            "libbray_runtime_scheduler.a"
        );

        assert_eq!(
            archive_file_name(NativeTarget::Aarch64MacOs, RuntimeArchiveKind::TestHost),
            "libbray_runtime_test_host.a"
        );
    }
}
