use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticEmissionFailure, DiagnosticEmissionLinkPlanFailure,
    DiagnosticEmissionPlanningFailure, DiagnosticId, DiagnosticKind, SeverityKind,
};
use bray_package_interface::InterfaceValidationError;
use bray_symbols::ProductIdentity;
use bray_target::TargetIdentity;

use super::common::emission_failure_diagnostics;
use super::evaluation::query_failure_diagnostics;
use super::linking::{link_plan_failure_diagnostics, staging_failure_diagnostics};
use super::model::ProductEmissionErrorKind;
use super::planning::planning_failure_diagnostics;
use super::terminal::{codegen_failure_diagnostics, package_interface_failure_diagnostics};
use crate::compilation::product::{codegen_backend_failure_kind, native_product_preparation_diagnostic};

const fn package_interface_validation_error(kind: &ProductEmissionErrorKind) -> Option<&InterfaceValidationError> {
    match kind {
        ProductEmissionErrorKind::PackageInterfaceEncoding(error)
        | ProductEmissionErrorKind::PackageImplementationValidation(error) => Some(error),
        _ => None,
    }
}

pub(super) fn product_emission_failure_diagnostics(
    kind: &ProductEmissionErrorKind,
    product: &ProductIdentity,
    target: &TargetIdentity,
) -> DiagnosticBag {
    match kind {
        ProductEmissionErrorKind::Cancelled => DiagnosticBag::new(),
        ProductEmissionErrorKind::ProductMismatch { requested, selected_package, .. } => DiagnosticBag::single(
            Diagnostic::new(
                DiagnosticId::new(0),
                DiagnosticKind::EmissionProductMismatch,
                SeverityKind::Error,
            )
            .with_arg(DiagnosticArg::actual_product_identity(bray_diagnostics::DiagnosticName::of(
                &requested,
            )))
            .with_arg(DiagnosticArg::expected_package_identity(bray_diagnostics::DiagnosticName::of(
                &selected_package,
            ))),
        ),
        ProductEmissionErrorKind::TargetMismatch { requested, selected } => DiagnosticBag::single(
            Diagnostic::new(
                DiagnosticId::new(0),
                DiagnosticKind::EmissionTargetMismatch,
                SeverityKind::Error,
            )
            .with_arg(DiagnosticArg::actual_product_identity(bray_diagnostics::DiagnosticName::of(
                &product,
            )))
            .with_arg(DiagnosticArg::actual_target_triple(bray_diagnostics::DiagnosticName::of(
                &requested,
            )))
            .with_arg(DiagnosticArg::expected_target_triple(bray_diagnostics::DiagnosticName::of(
                &selected,
            ))),
        ),
        ProductEmissionErrorKind::PackageInterfaceUnavailable
        | ProductEmissionErrorKind::PackageInterface(_)
        | ProductEmissionErrorKind::PackageInterfaceEncoding(_)
        | ProductEmissionErrorKind::PackageImplementationValidation(_)
        | ProductEmissionErrorKind::PackageImplementationContent(_) => match package_interface_validation_error(kind) {
            Some(error) => DiagnosticBag::single(error.clone().into_diagnostic(DiagnosticId::new(0))),
            None => package_interface_failure_diagnostics(kind, product, target).unwrap_or_default(),
        },
        ProductEmissionErrorKind::NativeIndexSizeLimitExceeded => {
            emission_failure_diagnostics(DiagnosticEmissionFailure::NativeIndexSizeLimitExceeded, product, target)
        }
        ProductEmissionErrorKind::NativeRead { path, kind } => emission_failure_diagnostics(
            DiagnosticEmissionFailure::NativeRead { path: path.clone(), kind: (*kind).into() },
            product,
            target,
        ),
        ProductEmissionErrorKind::Planning(error) => planning_failure_diagnostics(error, product, target),
        ProductEmissionErrorKind::MissingTestCatalogArtifact => emission_failure_diagnostics(
            DiagnosticEmissionFailure::Planning(DiagnosticEmissionPlanningFailure::MissingTestCatalogArtifact),
            product,
            target,
        ),
        // The compilation errors themselves explain this failure.
        ProductEmissionErrorKind::InvalidCompilation => DiagnosticBag::new(),
        ProductEmissionErrorKind::Codegen(error) => codegen_failure_diagnostics(error, product, target),
        ProductEmissionErrorKind::LibraryBitcode(error) => DiagnosticBag::single(
            native_product_preparation_diagnostic(codegen_backend_failure_kind(error), product, target),
        ),
        ProductEmissionErrorKind::MissingLinker => emission_failure_diagnostics(
            DiagnosticEmissionFailure::LinkPlan(DiagnosticEmissionLinkPlanFailure::MissingLinker),
            product,
            target,
        ),
        ProductEmissionErrorKind::UnexpectedLinker => emission_failure_diagnostics(
            DiagnosticEmissionFailure::LinkPlan(DiagnosticEmissionLinkPlanFailure::UnexpectedLinker),
            product,
            target,
        ),
        ProductEmissionErrorKind::Staging(error) => staging_failure_diagnostics(error, product, target),
        ProductEmissionErrorKind::LinkPlan(error) => link_plan_failure_diagnostics(error, product, target),
        ProductEmissionErrorKind::Link(diagnostics) => diagnostics.clone(),
        ProductEmissionErrorKind::Query(error) => query_failure_diagnostics(error, product, target),
    }
}

#[cfg(test)]
mod tests {
    use bray_codegen::CodegenFailure;
    use bray_diagnostics::DiagnosticKind;
    use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};
    use bray_target::TargetIdentity;
    use bray_testing::assert_goal_state_diagnostic_kind;

    use super::product_emission_failure_diagnostics;
    use crate::compilation::{ProductEmissionError, ProductEmissionErrorKind};

    #[test]
    fn request_routing_failures_preserve_both_selected_identities() {
        let requested_package = PackageIdentity::try_new("requested.package")
            .unwrap_or_else(|| panic!("requested package identity must be valid"));

        let requested = ProductIdentity::try_new(requested_package, "application")
            .unwrap_or_else(|| panic!("requested product identity must be valid"));

        let selected_package = PackageIdentity::try_new("selected.package")
            .unwrap_or_else(|| panic!("selected package identity must be valid"));

        let selected_target = TargetIdentity::try_new("selected-target")
            .unwrap_or_else(|| panic!("selected target identity must be valid"));

        let product_mismatch = product_emission_failure_diagnostics(
            &ProductEmissionErrorKind::ProductMismatch {
                requested: requested.clone(),
                selected_package,
                selected_kind: ProductKind::Executable,
            },
            &requested,
            &selected_target,
        );

        assert_goal_state_diagnostic_kind(&product_mismatch, DiagnosticKind::EmissionProductMismatch);

        let requested_target = TargetIdentity::try_new("requested-target")
            .unwrap_or_else(|| panic!("requested target identity must be valid"));

        let target_mismatch = product_emission_failure_diagnostics(
            &ProductEmissionErrorKind::TargetMismatch {
                requested: requested_target,
                selected: selected_target.clone(),
            },
            &requested,
            &selected_target,
        );

        assert_goal_state_diagnostic_kind(&target_mismatch, DiagnosticKind::EmissionTargetMismatch);
    }

    #[test]
    fn a_failed_library_bitcode_merge_reports_the_backend_message() {
        let package = PackageIdentity::try_new("example.package").expect("package identity must be valid");
        let product = ProductIdentity::try_new(package, "application").expect("product identity must be valid");
        let target = TargetIdentity::try_new("example-target").expect("target identity must be valid");

        let failure = CodegenFailure::backend_library("symbol multiply defined");

        let diagnostics =
            product_emission_failure_diagnostics(&ProductEmissionErrorKind::LibraryBitcode(failure), &product, &target);

        assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::NativeProductPreparationFailed);

        assert!(
            format!("{diagnostics:?}").contains("symbol multiply defined"),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn invalid_compilation_keeps_the_compilation_errors_as_its_only_diagnostics() {
        let package =
            PackageIdentity::try_new("example.package").unwrap_or_else(|| panic!("package identity must be valid"));

        let product = ProductIdentity::try_new(package, "application")
            .unwrap_or_else(|| panic!("product identity must be valid"));

        let target =
            TargetIdentity::try_new("example-target").unwrap_or_else(|| panic!("target identity must be valid"));

        let errors = bray_diagnostics::DiagnosticBag::single(bray_diagnostics::Diagnostic::new(
            bray_diagnostics::DiagnosticId::new(0),
            DiagnosticKind::CheckingCapacityExceeded,
            bray_diagnostics::SeverityKind::Error,
        ));

        let error = ProductEmissionError::invalid_compilation(errors.clone(), &product, &target);

        assert_eq!(error.kind(), &ProductEmissionErrorKind::InvalidCompilation);
        assert_eq!(error.diagnostics(), &errors);
    }
}
