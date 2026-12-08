use bray_diagnostics::DiagnosticInterfaceSymbolIdentity;
use bray_package_interface::{
    InterfaceSemanticCommitError, PackageInterfaceExportBuildError, PackageInterfaceExportSurfaceError,
};
use bray_symbols::{
    CallableSignatureTemplateError, SemanticValueStoreCreateError, SemanticValueStoreError, SymbolKind,
};

use crate::fact::FactQueryError;

/// Exact capacity, runtime compatibility or request failure preventing package-interface export.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PackageInterfaceInvalidCompilationCause {
    /// One package-interface capacity cannot represent the requested value.
    Capacity {
        capacity: bray_diagnostics::DiagnosticInterfaceCapacity,
        actual: u128,
    },
    /// Runtime requirements selected by executable templates are mutually incompatible.
    RuntimeRequirements(bray_runtime_interface::RuntimeRequirementsMergeError),
    /// The export request does not describe the compilation's library product.
    ExportRequestMismatch(PackageInterfaceRequestMismatch),
}

/// Way in which an export request does not describe the compilation's library product.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PackageInterfaceRequestMismatch {
    /// The compilation does not build a library.
    CompilationNotLibrary,
    /// The request names a product that is not a library.
    RequestNotLibrary,
    /// The request names a package other than the compiled package.
    PackageMismatch,
}

/// Exact package-interface traversal contract that could not be satisfied.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation::export) enum PackageInterfaceExportContract {
    /// Dependency loading completed without an interface-view collection.
    MissingLoadedDependencies,
    /// A resolved overload path did not identify an overload arm.
    MissingOverloadArm,
    /// The compilation symbol graph does not contain its package symbol.
    MissingPackageSymbol,
    /// A selected constant callable resolved to an imported interface symbol.
    NonLocalConstantCallable,
    /// A selected symbol does not have its exported declaration identity.
    MissingExportedDeclaration,
    /// A selected native boundary resolved to an imported interface symbol.
    NonLocalNativeBoundary,
    /// A selected executable template resolved to an imported interface symbol.
    NonLocalExecutableTemplate,
    /// The compiler-known catalog does not provide a required target property.
    MissingCompilerKnownTargetProperty,
    /// A nested executable-template key does not have an assigned identity.
    MissingNestedExecutableTemplate,
    /// A runtime-default owner does not have a stable symbol key.
    MissingRuntimeDefaultOwnerKey,
}

#[track_caller]
pub(in crate::compilation::export) fn export_contract_error(
    contract: PackageInterfaceExportContract,
) -> PackageInterfaceExportError {
    panic!("checked interface export contract failed: {contract:?}")
}

pub(in crate::compilation::export) fn capacity_export_error(
    capacity: bray_diagnostics::DiagnosticInterfaceCapacity,
    actual: impl TryInto<u128>,
) -> PackageInterfaceExportError {
    PackageInterfaceExportError::InvalidCompilationCause(PackageInterfaceInvalidCompilationCause::Capacity {
        capacity,
        actual: actual
            .try_into()
            .unwrap_or_else(|_| panic!("export capacity values fit in u128")),
    })
}

/// Failure while producing the current library product's public interface.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PackageInterfaceExportError {
    /// The first error diagnostic of the source or semantic results that prevented complete export.
    SourceDiagnostic(Box<bray_diagnostics::Diagnostic>),
    /// Export was cancelled before a complete interface could be committed.
    Cancelled,
    /// Query-runtime coordination prevented a complete interface from being committed.
    Query(FactQueryError),
    /// A capacity, runtime compatibility or request failure prevented export.
    InvalidCompilationCause(PackageInterfaceInvalidCompilationCause),
    /// The semantic-value store identity space was exhausted while preparing the interface.
    SemanticValueStoreCreate(SemanticValueStoreCreateError),
    /// A semantic-value operation failed while preparing the interface.
    SemanticValueStore(SemanticValueStoreError),
    /// A recovered public symbol cannot supply a stable external identity.
    RecoveredPublicSymbol(SymbolKind),
    /// Constant body evaluation could not complete for one exported callable.
    ConstantCallableEvaluation {
        declaration: DiagnosticInterfaceSymbolIdentity,
        cause: FactQueryError,
    },
    /// Preparing reusable native code for one exported declaration could not complete.
    ExecutableTemplateEvaluation {
        declaration: DiagnosticInterfaceSymbolIdentity,
        cause: FactQueryError,
    },
    /// Compiler coordination could not complete fragment discovery.
    FragmentCoordination(FactQueryError),
}

pub(in crate::compilation::export) fn source_diagnostic_export_error(
    diagnostics: &bray_diagnostics::DiagnosticBag,
) -> Option<PackageInterfaceExportError> {
    diagnostics
        .iter()
        .find(|diagnostic| diagnostic.severity() == bray_diagnostics::SeverityKind::Error)
        .map(|diagnostic| {
            // The failure owns the diagnostic after the query snapshot is released.
            PackageInterfaceExportError::SourceDiagnostic(Box::new(diagnostic.clone()))
        })
}

pub(in crate::compilation::export) fn constant_callable_evaluation_export_error(
    declaration: DiagnosticInterfaceSymbolIdentity,
    cause: FactQueryError,
) -> PackageInterfaceExportError {
    contextual_fact_query_export_error(cause, |cause| PackageInterfaceExportError::ConstantCallableEvaluation {
        declaration,
        cause,
    })
}

pub(in crate::compilation::export) fn executable_template_evaluation_export_error(
    declaration: DiagnosticInterfaceSymbolIdentity,
    cause: FactQueryError,
) -> PackageInterfaceExportError {
    contextual_fact_query_export_error(cause, |cause| PackageInterfaceExportError::ExecutableTemplateEvaluation {
        declaration,
        cause,
    })
}

pub(in crate::compilation::export) fn fragment_coordination_export_error(
    cause: FactQueryError,
) -> PackageInterfaceExportError {
    contextual_fact_query_export_error(cause, PackageInterfaceExportError::FragmentCoordination)
}

fn contextual_fact_query_export_error(
    cause: FactQueryError,
    contextualize: impl FnOnce(FactQueryError) -> PackageInterfaceExportError,
) -> PackageInterfaceExportError {
    match cause {
        FactQueryError::Cancelled => PackageInterfaceExportError::Cancelled,
        cause => contextualize(cause),
    }
}

pub(in crate::compilation::export) fn callable_signature_export_error(
    error: CallableSignatureTemplateError,
) -> PackageInterfaceExportError {
    fact_query_export_error(error.into())
}

pub(in crate::compilation::export) fn fact_query_export_error(error: FactQueryError) -> PackageInterfaceExportError {
    match error {
        FactQueryError::Cancelled => PackageInterfaceExportError::Cancelled,
        error => PackageInterfaceExportError::Query(error),
    }
}

pub(in crate::compilation::export) fn binding_query_export_error<Upstream>(
    error: bray_binder::BindingQueryError<Upstream>,
) -> PackageInterfaceExportError
where
    Upstream: Into<FactQueryError> + std::fmt::Debug,
{
    fact_query_export_error(crate::compilation::binder::binding_query_error(error))
}

#[track_caller]
pub(in crate::compilation::export) fn commit_error(cause: InterfaceSemanticCommitError) -> PackageInterfaceExportError {
    match cause {
        InterfaceSemanticCommitError::IdentityOverflow(table) => {
            capacity_export_error(
                bray_diagnostics::DiagnosticInterfaceCapacity::SemanticTable(semantic_table(table)),
                u64::from(u32::MAX) + 1,
            )
        }
        _ => panic!("compiler-assembled semantic fragment commit failed: {cause:?}"),
    }
}

#[track_caller]
pub(in crate::compilation::export) fn surface_error(
    cause: PackageInterfaceExportSurfaceError,
) -> PackageInterfaceExportError {
    match cause {
        PackageInterfaceExportSurfaceError::SymbolCountOverflow
        | PackageInterfaceExportSurfaceError::Surface(
            bray_package_interface::PackageInterfaceSurfaceBuildError::Identity(
                bray_symbols::ImportedIdentitySurfaceError::SymbolCountOverflow,
            ),
        ) => capacity_export_error(
            bray_diagnostics::DiagnosticInterfaceCapacity::Declarations,
            u64::from(u32::MAX) + 1,
        ),
        PackageInterfaceExportSurfaceError::Surface(
            bray_package_interface::PackageInterfaceSurfaceBuildError::DependencyCountOverflow,
        ) => capacity_export_error(
            bray_diagnostics::DiagnosticInterfaceCapacity::Dependencies,
            u64::from(u32::MAX) + 1,
        ),
        _ => panic!("compiler-assembled interface surface failed: {cause:?}"),
    }
}

#[track_caller]
pub(in crate::compilation::export) fn bundle_error(
    cause: PackageInterfaceExportBuildError,
) -> PackageInterfaceExportError {
    match cause {
        PackageInterfaceExportBuildError::Validation(
            cause @ (bray_package_interface::InterfaceValidationError::ResourceLimitExceeded { .. }
            | bray_package_interface::InterfaceValidationError::AllocationUnavailable { .. }),
        ) => fact_query_export_error(cause.into()),
        _ => panic!("compiler-assembled interface bundle failed: {cause:?}"),
    }
}

#[cfg(test)]
mod tests {

    use bray_symbols::{SemanticValueKind, SemanticValueStoreCreateError, SemanticValueStoreError};

    use super::{
        PackageInterfaceExportError, binding_query_export_error, constant_callable_evaluation_export_error,
        executable_template_evaluation_export_error, fact_query_export_error, fragment_coordination_export_error,
    };
    use crate::fact::{CompilationFactKey, FactCycle, FactQueryError, FactRuntimeFailure};

    #[test]
    fn semantic_commit_invariants_fail_at_the_export_boundary() {
        let panic = std::panic::catch_unwind(|| {
            super::commit_error(bray_package_interface::InterfaceSemanticCommitError::MissingReference {
                table: bray_package_interface::InterfaceSemanticTableKind::Type,
                reference: 7,
            })
        })
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("MissingReference"));
        assert!(message.contains("Type"));
        assert!(message.contains("7"));
    }

    #[test]
    fn fact_query_export_preserves_direct_and_nested_semantic_value_failures() {
        let semantic = SemanticValueStoreError::CapacityExhausted { kind: SemanticValueKind::Type };

        let expected = |error| PackageInterfaceExportError::Query(error);

        assert_eq!(
            fact_query_export_error(FactQueryError::SemanticValueStore(semantic)),
            expected(FactQueryError::SemanticValueStore(semantic))
        );

        let binding = crate::compilation::binder::binding_query_error(
            bray_binder::BindingQueryError::<FactQueryError>::SemanticValue(semantic),
        );

        assert_eq!(fact_query_export_error(binding.clone()), expected(binding));

        let create = FactQueryError::SemanticValueStoreCreate(SemanticValueStoreCreateError::IdentitySpaceExhausted);

        assert_eq!(fact_query_export_error(create.clone()), expected(create));
    }

    #[test]
    fn fact_query_export_preserves_coordination_failures_and_cancellation() {
        let runtime =
            FactQueryError::from(FactRuntimeFailure::UnitSourceCapacityExhausted { source_count: usize::MAX });

        assert_eq!(
            fact_query_export_error(runtime.clone()),
            PackageInterfaceExportError::Query(runtime)
        );

        let cycle = FactQueryError::Cycle(FactCycle::new([
            CompilationFactKey::SyntaxTree,
            CompilationFactKey::DeclarationTable,
            CompilationFactKey::SyntaxTree,
        ]));

        assert_eq!(
            fact_query_export_error(cycle.clone()),
            PackageInterfaceExportError::Query(cycle)
        );

        assert_eq!(
            fact_query_export_error(FactQueryError::Cancelled),
            PackageInterfaceExportError::Cancelled
        );

        assert_eq!(
            binding_query_export_error(bray_binder::BindingQueryError::<std::convert::Infallible>::Cancelled,),
            PackageInterfaceExportError::Cancelled
        );
    }

    #[test]
    fn contextual_query_export_errors_normalize_cancellation() {
        let declaration = bray_diagnostics::DiagnosticInterfaceSymbolIdentity::Package(bray_testing::diagnostic_name(
            "example.package",
        ));

        assert_eq!(
            constant_callable_evaluation_export_error(declaration.clone(), FactQueryError::Cancelled,),
            PackageInterfaceExportError::Cancelled
        );

        assert_eq!(
            executable_template_evaluation_export_error(declaration, FactQueryError::Cancelled,),
            PackageInterfaceExportError::Cancelled
        );

        assert_eq!(
            fragment_coordination_export_error(FactQueryError::Cancelled),
            PackageInterfaceExportError::Cancelled
        );
    }
    #[test]
    fn source_export_errors_preserve_the_actual_diagnostic() {
        use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, SeverityKind};

        let warning = Diagnostic::new(DiagnosticId::new(1), DiagnosticKind::BindingUnusedUsing, SeverityKind::Warning);

        let expected =
            Diagnostic::new(DiagnosticId::new(2), DiagnosticKind::BindingUnresolvedName, SeverityKind::Error)
                .with_arg(DiagnosticArg::declaration_name(bray_testing::diagnostic_name("missing")));

        let later = Diagnostic::new(DiagnosticId::new(3), DiagnosticKind::BindingUnresolvedName, SeverityKind::Error)
            .with_arg(DiagnosticArg::declaration_name(bray_testing::diagnostic_name("other")));

        let mut diagnostics = DiagnosticBag::new();

        diagnostics.add(warning);

        assert_eq!(super::source_diagnostic_export_error(&diagnostics), None);

        diagnostics.add_range([expected.clone(), later]);

        assert_eq!(
            super::source_diagnostic_export_error(&diagnostics),
            Some(super::PackageInterfaceExportError::SourceDiagnostic(Box::new(expected)))
        );
    }
}

const fn semantic_table(
    table: bray_package_interface::InterfaceSemanticTableKind,
) -> bray_diagnostics::DiagnosticInterfaceSemanticTable {
    use bray_diagnostics::DiagnosticInterfaceSemanticTable as Diagnostic;
    use bray_package_interface::InterfaceSemanticTableKind as Table;

    match table {
        Table::GenericSubstitution => Diagnostic::GenericSubstitution,
        Table::TraitApplication => Diagnostic::TraitApplication,
        Table::CallableInstance => Diagnostic::CallableInstance,
        Table::ImplementationInstance => Diagnostic::ImplementationInstance,
        Table::DependencyContract => Diagnostic::DependencyContract,
        Table::Type => Diagnostic::Type,
        Table::ConstantValue => Diagnostic::ConstantValue,
        Table::ConstantTerm => Diagnostic::ConstantTerm,
        Table::Implementation => Diagnostic::Implementation,
        Table::Coherence => Diagnostic::Coherence,
        Table::TargetDependency => Diagnostic::TargetDependency,
        Table::AbiDependency => Diagnostic::AbiDependency,
        Table::RuntimeRequirement => Diagnostic::RuntimeRequirement,
        Table::Provenance => Diagnostic::Provenance,
    }
}
