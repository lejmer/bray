use bray_target::{BuildTarget, NativeTarget, TargetCpu};

use crate::{
    InterfaceExecutableTemplate, InterfaceValidationError, InterfaceValidationLimits,
    PackageImplementationArtifactBuildError, PackageImplementationConfiguration,
};

use super::super::PackageImplementationArtifact;
use super::super::encoding::encode_artifact;
use super::support::{artifact_fixture, generic_callable_owner};

#[test]
fn truncated_headers_identify_the_exact_field() {
    let fixture = artifact_fixture();

    let artifact = PackageImplementationArtifact::try_new(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
        [fixture.body],
        [],
        [],
        [],
        InterfaceValidationLimits::default(),
    )
    .unwrap_or_else(|error| panic!("implementation artifact must validate: {error:?}"));

    let cases = [
        (7, crate::InterfaceValidationField::Magic),
        (9, crate::InterfaceValidationField::FormatRevision),
        (11, crate::InterfaceValidationField::LanguageRevision),
        (15, crate::InterfaceValidationField::ByteOrderMarker),
        (23, crate::InterfaceValidationField::RequiredFlags),
        (31, crate::InterfaceValidationField::DeclaredFileLength),
        (39, crate::InterfaceValidationField::DirectoryOffset),
        (47, crate::InterfaceValidationField::DirectoryLength),
        (79, crate::InterfaceValidationField::ContentHash),
        (111, crate::InterfaceValidationField::ArtifactHash),
    ];

    for (length, expected_field) in cases {
        let error = PackageImplementationArtifact::try_from_bytes(
            artifact.shared_bytes().expect("fixture `shared_bytes` call must succeed")[..length].to_vec(),
            InterfaceValidationLimits::default(),
        )
        .expect_err("truncated implementation header must be rejected");

        assert!(matches!(
            error,
            InterfaceValidationError::Truncated {
                context: crate::InterfaceValidationContext::Header,
                field,
                ..
            } if field == expected_field
        ));
    }
}

#[test]
fn artifacts_reject_duplicate_constant_body_owners() {
    let fixture = artifact_fixture();

    let result = PackageImplementationArtifact::try_new(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
        [fixture.body.clone(), fixture.body.clone()],
        [],
        [],
        [],
        InterfaceValidationLimits::default(),
    );

    assert_eq!(
        result,
        Err(PackageImplementationArtifactBuildError::DuplicateCallableBody(
            fixture.body.owner()
        ))
    );
}

#[test]
fn artifacts_reject_platform_services_on_nested_executable_templates() {
    let fixture = artifact_fixture();
    let owner = generic_callable_owner(&fixture.bundle);

    let root = InterfaceExecutableTemplate::new(owner, bray_ir::MirExecutableTemplateId::ROOT, 2, [1_u8, 2, 3])
        .unwrap_or_else(|| panic!("non-empty executable payload must be valid"));

    let nested = InterfaceExecutableTemplate::new(owner, bray_ir::MirExecutableTemplateId::new(1), 2, [4_u8, 5, 6])
        .map(|template| {
            template.with_platform_service(Some(bray_runtime_interface::PlatformServiceRole::StandardOutputFlush))
        })
        .unwrap_or_else(|| panic!("non-empty executable payload must be valid"));

    let result = PackageImplementationArtifact::try_new(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
        [],
        [root, nested],
        [],
        [],
        InterfaceValidationLimits::default(),
    );

    assert_eq!(
        result,
        Err(PackageImplementationArtifactBuildError::InvalidExecutableTemplateFamily(owner))
    );
}

#[test]
fn artifacts_reject_incomplete_executable_template_families() {
    let fixture = artifact_fixture();
    let owner = generic_callable_owner(&fixture.bundle);

    let root = InterfaceExecutableTemplate::new(owner, bray_ir::MirExecutableTemplateId::ROOT, 2, [1_u8, 2, 3])
        .unwrap_or_else(|| panic!("non-empty executable payload must be valid"));

    let identity = super::super::construction::implementation_identity(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
    );

    let bytes = encode_artifact(&identity, &[], std::slice::from_ref(&root), &[], &[], None, &[], &[])
        .unwrap_or_else(|error| panic!("test artifact must encode: {error:?}"));

    let result = PackageImplementationArtifact::try_from_bytes(bytes, InterfaceValidationLimits::default());

    assert_eq!(
        result,
        Err(crate::InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Directory,
            cause: crate::InterfaceMalformedCause::CountMismatch {
                field: crate::InterfaceValidationField::FamilySize,
                expected: 2,
                actual: 1,
            },
        })
    );
}

#[test]
fn artifacts_publish_complete_inspectable_identity_and_reject_configuration_mismatch() {
    let fixture = artifact_fixture();

    let artifact = PackageImplementationArtifact::try_new(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
        [],
        [],
        [],
        [],
        InterfaceValidationLimits::default(),
    )
    .unwrap_or_else(|error| panic!("identity artifact must validate: {error:?}"));

    let mut expected_runtime_requirements = fixture
        .bundle
        .semantics()
        .runtime_requirements()
        .iter()
        .map(crate::InterfaceRuntimeRequirement::requirements)
        .cloned()
        .collect::<Vec<_>>();

    expected_runtime_requirements.sort_unstable();
    expected_runtime_requirements.dedup();

    assert_eq!(artifact.identity().interface(), fixture.bundle.surface().identity());

    assert_eq!(artifact.identity().dependencies(), fixture.bundle.surface().dependencies());

    assert_eq!(artifact.identity().runtime_requirements(), expected_runtime_requirements);

    assert_eq!(
        artifact.identity().configuration(),
        fixture.bundle.implementation_configuration()
    );

    let selected_runtime = bray_runtime_interface::RuntimeIdentity::try_new("bray.runtime.test")
        .unwrap_or_else(|| panic!("test runtime identity must be valid"));

    let mismatched = PackageImplementationConfiguration::new(
        fixture.bundle.implementation_configuration().target_properties().clone(),
        Some(selected_runtime),
        fixture.bundle.implementation_configuration().runtime_abi(),
        fixture.bundle.implementation_configuration().panic_abi().clone(),
    );

    assert!(matches!(
        artifact.validate_configuration(&mismatched),
        Err(InterfaceValidationError::ImplementationConfigurationMismatch { .. })
    ));

    let selected_runtime_artifact = PackageImplementationArtifact::try_new(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        mismatched.clone(),
        [],
        [],
        [],
        [],
        InterfaceValidationLimits::default(),
    )
    .unwrap_or_else(|error| panic!("selected runtime identity must round trip: {error:?}"));

    assert_eq!(selected_runtime_artifact.identity().configuration(), &mismatched);

    assert!(matches!(
        selected_runtime_artifact.validate_configuration(fixture.bundle.implementation_configuration()),
        Err(InterfaceValidationError::ImplementationConfigurationMismatch { .. })
    ));

    let alternate_target = bray_ir::MirTargetContract::new(
        bray_target::NativeTarget::X86_64WindowsMsvc.profile(),
        fixture.bundle.implementation_configuration().runtime_abi(),
    );

    let alternate_target = PackageImplementationConfiguration::for_mir_target(
        &alternate_target,
        None,
        fixture.bundle.implementation_configuration().panic_abi().clone(),
    );

    assert_ne!(
        alternate_target.target_properties().machine(),
        artifact.identity().configuration().target_properties().machine()
    );

    assert_ne!(
        alternate_target.target_properties().properties(),
        artifact.identity().configuration().target_properties().properties()
    );

    assert!(matches!(
        artifact.validate_configuration(&alternate_target),
        Err(InterfaceValidationError::ImplementationConfigurationMismatch { .. })
    ));
}

#[test]
fn implementations_run_on_newer_cpus_but_not_on_older_ones() {
    let fixture = artifact_fixture();
    let base = fixture.bundle.implementation_configuration();

    let configuration = |cpu| {
        let target = BuildTarget::try_new(NativeTarget::X86_64LinuxGnu, cpu).expect("x86 CPUs must be selectable");

        PackageImplementationConfiguration::for_mir_target(
            &bray_ir::MirTargetContract::new(target.profile(), base.runtime_abi()),
            None,
            base.panic_abi().clone(),
        )
    };

    let artifact = PackageImplementationArtifact::try_new(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        configuration(TargetCpu::X86_64V2),
        [],
        [],
        [],
        [],
        InterfaceValidationLimits::default(),
    )
    .expect("an implementation for a selectable CPU must round trip");

    assert_eq!(artifact.identity().configuration(), &configuration(TargetCpu::X86_64V2));
    assert_eq!(artifact.validate_configuration(&configuration(TargetCpu::X86_64V2)), Ok(()));
    assert_eq!(artifact.validate_configuration(&configuration(TargetCpu::X86_64V3)), Ok(()));

    assert_eq!(
        artifact.validate_configuration(&configuration(TargetCpu::X86_64)),
        Err(InterfaceValidationError::ImplementationCpuMismatch {
            selected: TargetCpu::X86_64,
            required: TargetCpu::X86_64V2,
        })
    );
}

/// Encodes the fixture's identity and one owner's executable templates without build-time family checks.
fn encoded_templates(templates: &[InterfaceExecutableTemplate]) -> std::sync::Arc<[u8]> {
    let fixture = artifact_fixture();

    let identity = super::super::construction::implementation_identity(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
    );

    encode_artifact(&identity, &[], templates, &[], &[], None, &[], &[])
        .unwrap_or_else(|error| panic!("test artifact must encode: {error:?}"))
}

fn template(identity: u32, family_size: u32, payload: u8) -> InterfaceExecutableTemplate {
    let owner = generic_callable_owner(&artifact_fixture().bundle);

    InterfaceExecutableTemplate::new(owner, bray_ir::MirExecutableTemplateId::new(identity), family_size, [payload])
        .unwrap_or_else(|| panic!("non-empty executable payload must be valid"))
}

#[test]
fn executable_template_family_failures_name_the_directory_entry() {
    let service = Some(bray_runtime_interface::PlatformServiceRole::StandardOutputFlush);

    let nested = encoded_templates(&[
        template(0, 2, 1),
        template(1, 2, 2).with_platform_service(service),
    ]);

    assert_eq!(
        PackageImplementationArtifact::try_from_bytes(nested, InterfaceValidationLimits::default()).map(|_| ()),
        Err(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::ImplementationEntry { index: 2, raw_kind: 2 },
            cause: crate::InterfaceMalformedCause::Unsupported {
                field: crate::InterfaceValidationField::PlatformService,
            },
        })
    );
}

#[test]
fn executable_template_families_larger_than_one_discriminator_byte_load() {
    // Discriminators order by their little-endian bytes, so member 256 sorts before member 1.
    let family = (0..257).map(|identity| template(identity, 257, 1)).collect::<Vec<_>>();

    assert_eq!(
        PackageImplementationArtifact::try_from_bytes(encoded_templates(&family), InterfaceValidationLimits::default())
            .map(|_| ()),
        Ok(())
    );
}

#[test]
fn duplicate_directory_keys_are_reported_by_the_entry_that_repeats_them() {
    let fixture = artifact_fixture();

    let identity = super::super::construction::implementation_identity(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
    );

    let root = template(0, 1, 1);

    assert_eq!(
        encode_artifact(&identity, &[], &[root.clone(), root], &[], &[], None, &[], &[]).map(|_| ()),
        Err(PackageImplementationArtifactBuildError::InvalidArtifact(
            InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::Directory,
                cause: crate::InterfaceMalformedCause::DuplicateAt {
                    field: crate::InterfaceValidationField::PayloadDiscriminator,
                    index: 2,
                },
            }
        ))
    );
}

#[test]
fn header_and_identity_revisions_must_agree() {
    let fixture = artifact_fixture();

    let artifact = PackageImplementationArtifact::try_new(
        &fixture.interface,
        fixture.bundle.surface(),
        fixture.bundle.semantics(),
        fixture.bundle.implementation_configuration().clone(),
        [fixture.body],
        [],
        [],
        [],
        InterfaceValidationLimits::default(),
    )
    .unwrap_or_else(|error| panic!("test artifact must build: {error:?}"));

    let identity_revision = artifact.identity().language_revision();
    let header_revision = crate::InterfaceLanguageRevision::new(identity_revision.raw() + 1);

    let bytes = super::super::encoding::encode_with_native_variants(header_revision, &artifact, &[], &[])
        .unwrap_or_else(|error| panic!("test artifact must encode: {error:?}"));

    assert_eq!(
        PackageImplementationArtifact::try_from_bytes(bytes, InterfaceValidationLimits::default()).map(|_| ()),
        Err(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::ImplementationEntry { index: 0, raw_kind: 0 },
            cause: crate::InterfaceMalformedCause::ValueMismatch {
                field: crate::InterfaceValidationField::LanguageRevision,
                expected: u64::from(header_revision.raw()),
                actual: u64::from(identity_revision.raw()),
            },
        })
    );
}

#[test]
fn the_directory_must_end_where_the_file_ends() {
    let bytes = encoded_templates(&[template(0, 1, 1)]);
    let file_length = bytes.len() as u64;
    let directory_length = u64::from_le_bytes(bytes[40..48].try_into().expect("header holds the directory length"));

    let with_directory_length = |length: u64| {
        let mut bytes = bytes.to_vec();

        bytes[40..48].copy_from_slice(&length.to_le_bytes());

        PackageImplementationArtifact::try_from_bytes(bytes, InterfaceValidationLimits::default()).map(|_| ())
    };

    let short = directory_length - super::super::model::DIRECTORY_ENTRY_LENGTH as u64;

    assert_eq!(
        with_directory_length(short),
        Err(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Header,
            cause: crate::InterfaceMalformedCause::ValueMismatch {
                field: crate::InterfaceValidationField::DirectoryEnd,
                expected: file_length,
                actual: file_length - super::super::model::DIRECTORY_ENTRY_LENGTH as u64,
            },
        })
    );

    let offset = file_length - directory_length;

    assert_eq!(
        with_directory_length(u64::MAX),
        Err(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Header,
            cause: crate::InterfaceMalformedCause::RangeOverflow { offset, length: u64::MAX },
        })
    );
}
