use bray_runtime_interface::{
    BinarySymbolName, PanicAbiIdentity, ProtectedFrameAbiVersions, RuntimeAbiRole, RuntimeArtifactComponentMetadata,
    RuntimeArtifactId, RuntimeArtifactMetadata, RuntimeArtifactPurpose, RuntimeCapability, RuntimeContract,
    RuntimeIdentity, RuntimeNativeIndexMetadata, RuntimeRoleBinding,
};
use bray_target::NativeTarget;

use super::error::CommandError;
use super::package::RuntimeArchiveKind;

const RUNTIME_IDENTITY: &str = "bray.runtime.reference";
const PANIC_ABI: &str = "bray.panic.unwind";
const SCHEDULER_CAPABILITIES: [RuntimeCapability; 6] = [
    RuntimeCapability::CooperativeExecution,
    RuntimeCapability::LocalLanes,
    RuntimeCapability::MigratableLanes,
    RuntimeCapability::BlockingLanes,
    RuntimeCapability::ComputeLanes,
    RuntimeCapability::MainThreadLane,
];
const SUPPORTED_CAPABILITIES: [RuntimeCapability; 8] = [
    RuntimeCapability::PerformanceObservation,
    RuntimeCapability::CooperativeExecution,
    RuntimeCapability::LocalLanes,
    RuntimeCapability::MigratableLanes,
    RuntimeCapability::BlockingLanes,
    RuntimeCapability::ComputeLanes,
    RuntimeCapability::MainThreadLane,
    RuntimeCapability::Reactor,
];

pub(super) fn metadata(
    target: NativeTarget,
    indexes: impl IntoIterator<Item = RuntimeNativeIndexMetadata>,
) -> Result<RuntimeArtifactMetadata, CommandError> {
    let identity = RuntimeIdentity::try_new(RUNTIME_IDENTITY).ok_or(CommandError::MetadataContract)?;

    let artifact = RuntimeArtifactId::try_new(format!("{RUNTIME_IDENTITY}.{}", target.as_str()))
        .ok_or(CommandError::MetadataContract)?;

    let target_identity = target.identity();

    let panic_abi = PanicAbiIdentity::try_new(PANIC_ABI).ok_or(CommandError::MetadataContract)?;

    let contract = RuntimeContract::try_new(
        identity,
        artifact,
        bray_runtime_interface::EXECUTION_ABI_VERSION,
        ProtectedFrameAbiVersions::uniform(bray_runtime_interface::EXECUTION_ABI_VERSION),
        target_identity,
        panic_abi,
        SUPPORTED_CAPABILITIES,
        runtime_role_bindings()?,
    )
    .unwrap_or_else(|error| panic!("the runtime contract constants form a valid contract: {error:?}"));

    let mut metadata_components = Vec::new();

    for purpose in RuntimeArtifactPurpose::ALL {
        metadata_components.push(
            component_metadata(target, purpose, "bootstrap", RuntimeArchiveKind::Bootstrap.runtime_roles(), [])?
                .with_platform_services(RuntimeArchiveKind::Bootstrap.platform_services()),
        );

        metadata_components.push(component_metadata(
            target,
            purpose,
            "observation",
            RuntimeArchiveKind::Observation.runtime_roles(),
            [RuntimeCapability::PerformanceObservation],
        )?);

        if purpose == RuntimeArtifactPurpose::Product {
            for (kind, name, capabilities) in [
                (RuntimeArchiveKind::Host, "host", &[][..]),
                (RuntimeArchiveKind::Callback, "callback", &[][..]),
                (RuntimeArchiveKind::Scheduler, "scheduler", &SCHEDULER_CAPABILITIES[..]),
                (RuntimeArchiveKind::Cancellation, "cancellation", &[][..]),
                (RuntimeArchiveKind::Event, "event", &[RuntimeCapability::Reactor][..]),
            ] {
                metadata_components.push(component_metadata(
                    target,
                    purpose,
                    name,
                    kind.runtime_roles(),
                    capabilities.iter().copied(),
                )?);
            }
        }

        if purpose == RuntimeArtifactPurpose::TestRunner {
            metadata_components.push(
                component_metadata(
                    target,
                    purpose,
                    "test_host",
                    RuntimeArchiveKind::TestHost.runtime_roles(),
                    SCHEDULER_CAPABILITIES.into_iter().chain([RuntimeCapability::Reactor]),
                )?
                .with_platform_services(RuntimeArchiveKind::TestHost.platform_services()),
            );
        }
    }

    Ok(RuntimeArtifactMetadata::try_new(contract, metadata_components, indexes)
        .unwrap_or_else(|error| {
        panic!("runtime artifact metadata of the constant components and one published index per purpose is valid: {error:?}")
    }))
}

fn component_metadata(
    target: NativeTarget,
    purpose: RuntimeArtifactPurpose,
    name: &str,
    roles: impl IntoIterator<Item = RuntimeAbiRole>,
    capabilities: impl IntoIterator<Item = RuntimeCapability>,
) -> Result<RuntimeArtifactComponentMetadata, CommandError> {
    let identity = component_identity(target, purpose, name)?;

    Ok(
        RuntimeArtifactComponentMetadata::try_new(identity, purpose, roles, capabilities)
            .unwrap_or_else(|error| panic!("runtime component metadata built from its constants is valid: {error:?}")),
    )
}

fn component_identity(
    target: NativeTarget,
    purpose: RuntimeArtifactPurpose,
    name: &str,
) -> Result<RuntimeArtifactId, CommandError> {
    RuntimeArtifactId::try_new(format!("{RUNTIME_IDENTITY}.{}.{}.{}", target.as_str(), purpose.as_str(), name,))
        .ok_or(CommandError::MetadataContract)
}

pub(in crate::runtime_artifact) fn runtime_role_archive(role: RuntimeAbiRole) -> Option<RuntimeArchiveKind> {
    use bray_runtime_interface::RuntimeRoleArtifact;

    Some(match role.artifact_owner() {
        RuntimeRoleArtifact::Compiler => return None,
        RuntimeRoleArtifact::Bootstrap => RuntimeArchiveKind::Bootstrap,
        RuntimeRoleArtifact::Observation => RuntimeArchiveKind::Observation,
        RuntimeRoleArtifact::Host => RuntimeArchiveKind::Host,
        RuntimeRoleArtifact::Callback => RuntimeArchiveKind::Callback,
        RuntimeRoleArtifact::Scheduler => RuntimeArchiveKind::Scheduler,
        RuntimeRoleArtifact::Cancellation => RuntimeArchiveKind::Cancellation,
        RuntimeRoleArtifact::Event => RuntimeArchiveKind::Event,
        RuntimeRoleArtifact::TestHost => RuntimeArchiveKind::TestHost,
    })
}

fn runtime_role_bindings() -> Result<Vec<RuntimeRoleBinding>, CommandError> {
    let bindings: Vec<_> = RuntimeAbiRole::ALL
        .into_iter()
        .filter_map(|role| role.native_symbol().map(|name| (role, name)))
        .map(|(role, name)| {
            let symbol = BinarySymbolName::try_new(name).ok_or(CommandError::MetadataContract)?;

            Ok(RuntimeRoleBinding::new(role, symbol, role.implementation()))
        })
        .collect::<Result<_, _>>()?;

    Ok(bindings)
}

#[cfg(test)]
mod tests {
    use bray_runtime_interface::{
        PlatformServiceRole, RuntimeAbiRole, RuntimeArtifactDigest, RuntimeArtifactPurpose, RuntimeNativeIndexMetadata,
    };
    use bray_target::NativeTarget;

    use super::{RuntimeArchiveKind, metadata, runtime_role_archive, runtime_role_bindings};

    #[test]
    fn runtime_metadata_covers_every_native_target_reproducibly() {
        for target in NativeTarget::ALL {
            let indexes = RuntimeArtifactPurpose::ALL.map(|purpose| {
                RuntimeNativeIndexMetadata::try_new(
                    purpose,
                    format!("{}.json", purpose.as_str()),
                    RuntimeArtifactDigest::new([7; 32]),
                )
                .expect("test index name must be valid")
            });

            let first = metadata(target, indexes.clone())
                .unwrap_or_else(|error| panic!("runtime metadata must be valid: {error}"));

            let second =
                metadata(target, indexes).unwrap_or_else(|error| panic!("runtime metadata must be valid: {error}"));

            assert_eq!(first, second);
            assert_eq!(first.contract().target().as_str(), target.as_str());
            assert_eq!(first.components().len(), 10);

            let observation = first
                .components()
                .iter()
                .find(|component| component.identity().as_str().ends_with("product.observation"))
                .unwrap_or_else(|| panic!("runtime metadata must contain observation support"));

            assert_eq!(
                observation.roles(),
                &[
                    RuntimeAbiRole::MemoryObservationBegin,
                    RuntimeAbiRole::MemoryAllocationObservation,
                    RuntimeAbiRole::MemoryCopyObservation,
                    RuntimeAbiRole::PerformanceIntervalBegin,
                    RuntimeAbiRole::PerformanceIntervalEnd,
                ]
            );

            let callback = first
                .components()
                .iter()
                .find(|component| component.identity().as_str().ends_with("product.callback"))
                .unwrap_or_else(|| panic!("runtime metadata must contain callback support"));

            let callback_roles = RuntimeAbiRole::ALL
                .into_iter()
                .filter(|role| {
                    role.source_declaration().is_none()
                        && runtime_role_archive(*role) == Some(RuntimeArchiveKind::Callback)
                })
                .collect::<Vec<_>>();

            assert_eq!(callback.roles(), callback_roles);

            let bootstrap = first
                .components()
                .iter()
                .find(|component| component.identity().as_str().ends_with("product.bootstrap"))
                .unwrap_or_else(|| panic!("runtime metadata must contain bootstrap support"));

            assert_eq!(
                bootstrap.roles(),
                RuntimeAbiRole::ALL
                    .into_iter()
                    .filter(|role| {
                        role.source_artifact() == Some(bray_runtime_interface::RuntimeRoleArtifact::Bootstrap)
                    })
                    .collect::<Vec<_>>()
            );

            assert_eq!(
                bootstrap.platform_services(),
                RuntimeArchiveKind::Bootstrap.platform_services().collect::<Vec<_>>()
            );

            let test_host = first
                .components()
                .iter()
                .find(|component| component.identity().as_str().ends_with("test_runner.test_host"))
                .unwrap_or_else(|| panic!("runtime metadata must contain test output support"));

            assert_eq!(
                test_host.platform_services(),
                &[
                    PlatformServiceRole::StandardInputRead,
                    PlatformServiceRole::StandardInputLock,
                    PlatformServiceRole::StandardInputUnlock,
                    PlatformServiceRole::StandardOutputWrite,
                    PlatformServiceRole::StandardOutputFlush,
                    PlatformServiceRole::StandardOutputLock,
                    PlatformServiceRole::StandardOutputUnlock,
                    PlatformServiceRole::StandardErrorWrite,
                    PlatformServiceRole::StandardErrorFlush,
                    PlatformServiceRole::StandardErrorLock,
                    PlatformServiceRole::StandardErrorUnlock,
                ]
            );

            assert_eq!(
                first.encode_json().unwrap_or_else(|_| panic!("runtime metadata must encode")),
                second.encode_json().unwrap_or_else(|_| panic!("runtime metadata must encode"))
            );
        }
    }

    #[test]
    fn packaged_contract_names_every_exported_runtime_role() {
        let bindings =
            runtime_role_bindings().unwrap_or_else(|error| panic!("runtime role bindings must be valid: {error}"));

        let roles: Vec<_> = bindings.iter().map(|binding| binding.role()).collect();

        let exported = RuntimeAbiRole::ALL
            .into_iter()
            .filter(|role| role.native_symbol().is_some())
            .collect::<Vec<_>>();

        assert_eq!(roles, exported);

        assert!(
            bindings
                .iter()
                .any(|binding| binding.role() == RuntimeAbiRole::TestEntrySelection)
        );
    }
}
