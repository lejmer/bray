use bray_diagnostics::{
    DiagnosticArgName, DiagnosticArgValue, DiagnosticFailureValue, DiagnosticKind,
    DiagnosticNativeProductFailureKind, DiagnosticSemanticValueFailure,
};
use bray_symbols::{PackageIdentity, ProductIdentity, SemanticValueKind, SemanticValueStoreError};
use bray_testing::assert_goal_state_diagnostic_kind;

use super::link_input::diagnostic_native_link_input_failure;
use super::presentation::native_product_failure_kind;
use super::query::fact_query_failure_kind;
use super::{
    NativeLinkInputPlanningError, NativeProductPlanningError, codegen_preparation_failure_kind,
    native_product_preparation_diagnostic,
};
use crate::fact::FactQueryError;

#[test]
fn absent_standard_library_is_preserved_through_native_product_diagnostics() {
    let error =
        NativeProductPlanningError::Codegen(crate::CodegenPreparationError::MissingStandardLibrary);

    assert_eq!(
        native_product_failure_kind(&error),
        Some(DiagnosticNativeProductFailureKind::MissingStandardLibrary)
    );

    let diagnostic = native_product_preparation_diagnostic(
        DiagnosticNativeProductFailureKind::MissingStandardLibrary,
        &ProductIdentity::try_new(
            PackageIdentity::try_new("example.output").expect("fixture package identity"),
            "library",
        )
        .expect("fixture product identity"),
        &bray_target::TargetIdentity::try_new("x86_64-unknown-linux-gnu").expect("fixture target identity"),
    );

    assert!(diagnostic.notes().iter().any(|note| {
        note.kind() == bray_diagnostics::DiagnosticNoteKind::StandardLibraryDependencyRequired
    }));
}

#[test]
fn runtime_selection_reports_unresolved_native_symbol() {
    let error = NativeProductPlanningError::NativeResolution(
        bray_native_artifact::NativeResolutionError::Unresolved(
            bray_symbols::NativeSymbolContract::required_name(
                bray_base::NonEmptySharedStr::try_new("runtime_missing")
                    .expect("test symbol must be nonempty"),
            ),
        ),
    );

    let failure = native_product_failure_kind(&error)
        .unwrap_or_else(|| panic!("runtime selection failure must diagnose"));

    let DiagnosticNativeProductFailureKind::NativeResolution(detail) = failure else {
        panic!("native resolution must retain its exact diagnostic leaf");
    };

    assert_eq!(detail.reason(), "native_symbol_unresolved");

    assert!(matches!(
        detail.context()[0].value(),
        DiagnosticFailureValue::Name(symbol) if symbol == "runtime_missing"
    ));
}

#[test]
fn codegen_preparation_reports_mir_capacity() {
    let failure = codegen_preparation_failure_kind(
        &crate::compilation::CodegenPreparationError::MirCapacity(
            bray_ir::MirCapacityError::IdentityCapacityExceeded,
        ),
    )
    .unwrap_or_else(|| panic!("codegen preparation failure must diagnose"));

    let DiagnosticNativeProductFailureKind::CodegenMirCapacityExceeded = failure else {
        panic!("MIR capacity failure must retain its diagnostic category");
    };
}

#[test]
fn native_product_evaluation_failures_preserve_specific_reasons() {
    use DiagnosticNativeProductFailureKind as Kind;

    let capacity = SemanticValueStoreError::CapacityExhausted {
        kind: SemanticValueKind::ConstantValue,
    };

    let cases = [
        (
            FactQueryError::MirCapacity(bray_ir::MirCapacityError::IdentityCapacityExceeded),
            Kind::CodegenMirCapacityExceeded,
        ),
        (
            FactQueryError::SemanticValueStore(capacity),
            Kind::EvaluationSemanticValue(DiagnosticSemanticValueFailure::CapacityExhausted {
                kind: "constant_value",
            }),
        ),
    ];

    for (error, expected) in cases {
        assert_eq!(fact_query_failure_kind(&error), Some(expected));
    }
}

#[test]
fn native_link_input_failures_use_stable_leaf_fields() {
    let failure =
        diagnostic_native_link_input_failure(&NativeLinkInputPlanningError::InvalidRequirement {
            requirement: bray_symbols::NativeLinkRequirement::new(
                bray_base::NonEmptySharedStr::try_new("provider")
                    .expect("fixture native name must be nonempty"),
                bray_symbols::NativeLinkKind::Static,
            ),
            provenance: bray_linker::LinkInputProvenance::Package(
                PackageIdentity::try_new("example.provider")
                    .expect("fixture package identity must be valid"),
            ),
        });

    assert_eq!(
        failure,
        bray_diagnostics::DiagnosticNativeLinkInputFailure::InvalidRequirement {
            name: bray_diagnostics::DiagnosticSnippet::new("provider"),
            link_kind: bray_diagnostics::DiagnosticNativeLinkKind::Static,
            provenance_kind: "package",
            provenance_identity: Some(bray_testing::diagnostic_name("example.provider")),
        }
    );
}

#[test]
fn native_product_failures_preserve_exact_product_target_and_reason() {
    let package = PackageIdentity::try_new("example")
        .unwrap_or_else(|| panic!("test package identity must be valid"));

    let product = ProductIdentity::try_new(package, "application")
        .unwrap_or_else(|| panic!("test product identity must be valid"));

    let diagnostics = NativeProductPlanningError::MissingRuntime
        .diagnostic(&product, &windows_target())
        .unwrap_or_else(|| panic!("terminal native product failure must diagnose"));

    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::NativeProductPreparationFailed);

    let diagnostic = diagnostics
        .iter()
        .next()
        .unwrap_or_else(|| panic!("test diagnostic must exist"));

    assert!(diagnostic.args().iter().any(|arg| {
        arg.name() == DiagnosticArgName::NativeProductFailureKind
            && matches!(
                arg.value(),
                DiagnosticArgValue::NativeProductFailureKind(
                    DiagnosticNativeProductFailureKind::MissingRuntime
                )
            )
    }));

    assert!(diagnostic.notes().is_empty());
}

#[test]
fn native_library_failures_preserve_product_target_and_exact_symbol() {
    let package =
        PackageIdentity::try_new("example").expect("fixture package identity must be valid");

    let product = ProductIdentity::try_new(package, "application")
        .expect("fixture product identity must be valid");

    let error = NativeProductPlanningError::NativeResolution(
        bray_native_artifact::NativeResolutionError::Unresolved(
            bray_symbols::NativeSymbolContract::required_name(
                bray_base::NonEmptySharedStr::try_new("provider_entry")
                    .expect("fixture non empty shared str must be valid"),
            ),
        ),
    );

    let diagnostics = error
        .diagnostic(&product, &windows_target())
        .expect("fixture `diagnostic` call must succeed");

    assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::NativeProductPreparationFailed);

    let diagnostic = diagnostics
        .iter()
        .next()
        .expect("fixture iterator must provide its expected item");

    assert!(diagnostic.args().iter().any(|arg| matches!(arg.value(),
        DiagnosticArgValue::NativeProductFailureKind(DiagnosticNativeProductFailureKind::NativeResolution(detail))
        if detail.reason() == "native_symbol_unresolved"
            && detail.context().iter().any(|field| matches!(field.value(), DiagnosticFailureValue::Name(name) if name == "provider_entry"))
    )));
}

#[test]
fn capacity_failures_do_not_claim_a_compiler_defect() {
    let product = ProductIdentity::try_new(
        PackageIdentity::try_new("example").expect("fixture package identity must be valid"),
        "application",
    )
    .expect("fixture product identity must be valid");

    let diagnostic = native_product_preparation_diagnostic(
        DiagnosticNativeProductFailureKind::CodegenMirCapacityExceeded,
        &product,
        &windows_target(),
    );

    assert!(diagnostic.notes().is_empty());
    assert!(diagnostic.labels().is_empty());
}

fn windows_target() -> bray_target::TargetIdentity {
    bray_target::TargetIdentity::try_new("x86_64-pc-windows-msvc")
        .expect("fixture target identity must be valid")
}
