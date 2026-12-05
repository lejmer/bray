use std::collections::BTreeSet;
use std::io::ErrorKind;

use bray_syntax::SyntaxKind;

use super::{
    DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticArtifactDigest,
    DiagnosticArtifactDigestAlgorithm, DiagnosticIoErrorKind, DiagnosticNameKind,
    DiagnosticNativeLinkInputFailure, DiagnosticNativeProductFailureDetail,
    DiagnosticNativeProductFailureKind,
};

#[test]
fn diagnostic_args_pair_stable_names_with_typed_values() {
    let arg = DiagnosticArg::new(
        DiagnosticArgName::Character,
        DiagnosticArgValue::Character('\u{0}'),
    );

    assert_eq!(arg.name(), DiagnosticArgName::Character);
    assert_eq!(arg.name().as_str(), "character");
    assert_eq!(arg.value(), &DiagnosticArgValue::Character('\u{0}'));
}

#[test]
fn syntax_args_keep_syntax_kind_values_typed() {
    let arg = DiagnosticArg::expected_syntax_kind(SyntaxKind::FuncKeyword);

    assert_eq!(arg.name(), DiagnosticArgName::ExpectedSyntaxKind);
    assert_eq!(arg.name().as_str(), "expected_syntax_kind");

    assert_eq!(
        arg.value(),
        &DiagnosticArgValue::SyntaxKind(SyntaxKind::FuncKeyword)
    );
}

#[test]
fn artifact_mismatch_args_keep_expected_and_actual_values_typed() {
    let digest =
        DiagnosticArtifactDigest::new(DiagnosticArtifactDigestAlgorithm::Blake3, [0_u8; 32]);

    let expected_digest = DiagnosticArg::expected_artifact_digest(digest.clone());
    let actual_length = DiagnosticArg::actual_byte_count(4);

    assert_eq!(
        expected_digest.name(),
        DiagnosticArgName::ExpectedArtifactDigest
    );

    assert_eq!(
        expected_digest.value(),
        &DiagnosticArgValue::ArtifactDigest(digest)
    );

    assert_eq!(actual_length.name(), DiagnosticArgName::ActualByteCount);
    assert_eq!(actual_length.value(), &DiagnosticArgValue::ByteCount(4));
}

#[test]
fn declaration_args_keep_names_and_module_surface_values_typed() {
    let name = DiagnosticArg::declaration_name(crate::DiagnosticName::new("Point"));
    let named_member = DiagnosticArg::trait_member_name(crate::DiagnosticName::new("get"));
    let lifecycle_member = DiagnosticArg::trait_member_kind(SyntaxKind::EnterKeyword);
    let visibility = DiagnosticArg::expected_visibility(super::DiagnosticVisibility::Public);
    let trust = DiagnosticArg::actual_module_trust(super::DiagnosticModuleTrust::Ordinary);

    assert_eq!(name.name(), DiagnosticArgName::DeclarationName);
    assert_eq!(name.name().as_str(), "declaration_name");

    assert_eq!(
        name.value(),
        &DiagnosticArgValue::DeclarationName(crate::DiagnosticName::new("Point"))
    );

    assert_eq!(named_member.name(), DiagnosticArgName::TraitMemberName);
    assert_eq!(named_member.name().as_str(), "trait_member_name");

    assert_eq!(
        named_member.value(),
        &DiagnosticArgValue::DeclarationName(crate::DiagnosticName::new("get"))
    );

    assert_eq!(
        lifecycle_member.value(),
        &DiagnosticArgValue::SyntaxKind(SyntaxKind::EnterKeyword)
    );

    assert_eq!(
        visibility.value(),
        &DiagnosticArgValue::Visibility(super::DiagnosticVisibility::Public)
    );

    assert_eq!(
        trust.value(),
        &DiagnosticArgValue::ModuleTrust(super::DiagnosticModuleTrust::Ordinary)
    );

    assert_eq!(super::DiagnosticVisibility::Internal.as_str(), "internal");
    assert_eq!(super::DiagnosticModuleTrust::Trusted.as_str(), "trusted");
}

#[test]
fn binding_args_keep_reference_names_and_expected_categories_typed() {
    let name = DiagnosticArg::referenced_name(crate::DiagnosticName::new("Point"));
    let kind = DiagnosticArg::expected_name_kind(DiagnosticNameKind::Type);

    assert_eq!(name.name(), DiagnosticArgName::ReferencedName);
    assert_eq!(name.name().as_str(), "referenced_name");

    assert_eq!(
        name.value(),
        &DiagnosticArgValue::ReferencedName(crate::DiagnosticName::new("Point"))
    );

    assert_eq!(kind.name(), DiagnosticArgName::ExpectedNameKind);
    assert_eq!(kind.name().as_str(), "expected_name_kind");

    assert_eq!(
        kind.value(),
        &DiagnosticArgValue::NameKind(DiagnosticNameKind::Type)
    );

    assert_eq!(
        DiagnosticNameKind::CallableOverload.as_str(),
        "callable_overload"
    );
}

#[test]
fn diagnostic_io_error_kinds_keep_stable_categories() {
    assert_eq!(
        DiagnosticIoErrorKind::from(ErrorKind::NotFound),
        DiagnosticIoErrorKind::NotFound
    );

    assert_eq!(
        DiagnosticIoErrorKind::from(ErrorKind::ConnectionReset),
        DiagnosticIoErrorKind::Other
    );

    assert_eq!(DiagnosticIoErrorKind::NotFound.as_str(), "not_found");
}

#[test]
fn native_product_failure_keys_are_unique_and_domain_named() {
    use DiagnosticNativeProductFailureKind as Kind;

    let failures = [
        Kind::CodegenBackendNotSelected,
        Kind::MissingRuntime,
        Kind::MissingStandardLibrary,
        Kind::InvalidNativeLinkInput(DiagnosticNativeLinkInputFailure::InvalidRequirement {
            name: crate::DiagnosticSnippet::new("native"),
            link_kind: crate::DiagnosticNativeLinkKind::Dynamic,
            provenance_kind: "package",
            provenance_identity: Some(crate::DiagnosticName::new("test")),
        }),
        Kind::EvaluationCycle(crate::DiagnosticEvaluationFailureDetail::new("cycle", [])),
        Kind::CodegenTargetUnsupportedProfile,
        Kind::RuntimeSelectionIncompatible(native_product_detail(
            "runtime_selection_runtime_identity_mismatch",
        )),
        Kind::RuntimeSelectionMissingRoleOwner(native_product_detail(
            "runtime_selection_missing_role_owner",
        )),
        Kind::RuntimeSelectionMissingCapabilityOwner(native_product_detail(
            "runtime_selection_missing_capability_owner",
        )),
        Kind::CodegenBackendUnsupportedTarget,
        Kind::CodegenBackendUnsupportedArtifact(native_product_detail(
            "codegen_backend_unsupported_artifact",
        )),
        Kind::CodegenBackendInvalidConfiguration,
        Kind::CodegenBackendResourceExhausted,
        Kind::CodegenBackendLibraryFailure(native_product_detail(
            "codegen_backend_library_failure",
        )),
        Kind::CodegenBackendToolFailure(native_product_detail("codegen_backend_tool_failure")),
        Kind::CodegenBackendArtifactConstruction(native_product_detail(
            "codegen_backend_artifact_construction",
        )),
        Kind::CodegenBackendUnavailable,
        Kind::CodegenMirCapacityExceeded,
        Kind::CodegenInvalidAbiMapping(None),
        Kind::CodegenUnsupportedType(native_product_detail("codegen_unsupported_type")),
        Kind::CodegenLayoutOverflow(native_product_detail("codegen_layout_overflow")),
    ];

    let keys = failures
        .each_ref()
        .map(DiagnosticNativeProductFailureKind::as_str);

    let unique = keys.into_iter().collect::<BTreeSet<_>>();

    assert_eq!(unique.len(), failures.len());

    for key in keys {
        let components = key.split('_').collect::<BTreeSet<_>>();

        for forbidden in ["fact", "query", "witness"] {
            assert!(!components.contains(forbidden), "{key}");
        }
    }
}

fn native_product_detail(reason: &'static str) -> DiagnosticNativeProductFailureDetail {
    DiagnosticNativeProductFailureDetail::new(reason, [])
}
