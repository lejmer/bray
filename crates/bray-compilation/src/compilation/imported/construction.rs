use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArtifactDigest, DiagnosticArtifactDigestAlgorithm, DiagnosticBag,
    DiagnosticGenericArgumentKind, DiagnosticId, DiagnosticInterfaceLimit, DiagnosticInterfaceSemanticProblem,
    DiagnosticInterfaceSymbolGraphProblem, DiagnosticKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind,
    DiagnosticSemanticContentProblem, DiagnosticSemanticValueKind, SeverityKind,
};
use bray_package_interface::{ImportedSymbolConstructionError, InterfaceSemanticInternError};
use bray_symbols::{
    GenericArgumentKind, GenericSubstitutionShapeError, ImportedInterfaceId, PackageIdentity, SemanticValueKind,
    SemanticValueStoreError, diagnostic_external_symbol_identity, diagnostic_symbol_kind,
};

use super::diagnostic::contextual_interface_diagnostic;
use crate::compilation::diagnostics::diagnostic_interface_symbol_reference;
use crate::request::DependencyInterfaceInput;

pub(super) fn dependency_graph_capacity_diagnostics(
    compilation: &super::super::Compilation,
    limit: DiagnosticInterfaceLimit,
    actual: u64,
    maximum: u64,
) -> DiagnosticBag {
    contextual_dependency_diagnostic(
        compilation,
        None,
        Diagnostic::new(
            DiagnosticId::new(0),
            DiagnosticKind::InterfaceSymbolCapacityExceeded,
            SeverityKind::Error,
        )
        .with_arg(DiagnosticArg::actual_package_identity(bray_diagnostics::DiagnosticName::of(
            &compilation.package_identity(),
        )))
        .with_arg(DiagnosticArg::interface_limit(limit))
        .with_arg(DiagnosticArg::actual_count(actual))
        .with_arg(DiagnosticArg::maximum_count(maximum)),
    )
}

pub(super) fn dependency_graph_diagnostics(
    compilation: &super::super::Compilation,
    error: ImportedSymbolConstructionError,
) -> DiagnosticBag {
    let (mut diagnostic, primary, related) = imported_symbol_diagnostic(error, compilation.package_identity());

    if let Some(related) = related
        .and_then(|interface| compilation.dependency_interface_input(interface))
        .and_then(DependencyInterfaceInput::dependency_span)
    {
        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::ConflictingDependency,
            related,
        ));
    }

    contextual_dependency_diagnostic(compilation, primary, diagnostic)
}

fn contextual_dependency_diagnostic(
    compilation: &super::super::Compilation,
    interface: Option<ImportedInterfaceId>,
    diagnostic: Diagnostic,
) -> DiagnosticBag {
    if let Some(input) = interface.and_then(|id| compilation.dependency_interface_input(id)) {
        contextual_interface_diagnostic(diagnostic, input)
    } else {
        DiagnosticBag::single(diagnostic)
    }
}

fn imported_symbol_diagnostic(
    error: ImportedSymbolConstructionError,
    package: &PackageIdentity,
) -> (Diagnostic, Option<ImportedInterfaceId>, Option<ImportedInterfaceId>) {
    use bray_symbols::ImportedSymbolSkeletonBuildError;

    let (kind, args, primary, related) = match error {
        ImportedSymbolConstructionError::DuplicatePackage { package, first, duplicate } => (
            DiagnosticKind::InterfaceDuplicatePackage,
            vec![DiagnosticArg::actual_package_identity(
                bray_diagnostics::DiagnosticName::of(&package),
            )],
            Some(duplicate),
            Some(first),
        ),
        ImportedSymbolConstructionError::MissingDependency { importing, package } => (
            DiagnosticKind::InterfaceMissingDependency,
            vec![DiagnosticArg::expected_package_identity(
                bray_diagnostics::DiagnosticName::of(&package),
            )],
            Some(importing),
            None,
        ),
        ImportedSymbolConstructionError::DependencyProductMismatch { importing, expected, actual, .. } => (
            DiagnosticKind::InterfaceDependencyProductMismatch,
            vec![
                DiagnosticArg::expected_product_identity(bray_diagnostics::DiagnosticName::of(&expected)),
                DiagnosticArg::actual_product_identity(bray_diagnostics::DiagnosticName::of(&actual)),
            ],
            Some(importing),
            None,
        ),
        ImportedSymbolConstructionError::DependencyContentMismatch { importing, expected, actual, .. } => (
            DiagnosticKind::InterfaceDependencyContentMismatch,
            vec![
                DiagnosticArg::expected_artifact_digest(DiagnosticArtifactDigest::new(
                    DiagnosticArtifactDigestAlgorithm::Blake3,
                    *expected.as_bytes(),
                )),
                DiagnosticArg::actual_artifact_digest(DiagnosticArtifactDigest::new(
                    DiagnosticArtifactDigestAlgorithm::Blake3,
                    *actual.as_bytes(),
                )),
            ],
            Some(importing),
            None,
        ),
        ImportedSymbolConstructionError::SymbolOutOfBounds { interface, symbol } => (
            DiagnosticKind::InterfaceSymbolReferenceInvalid,
            vec![DiagnosticArg::interface_record_index(symbol.raw())],
            Some(interface),
            None,
        ),
        ImportedSymbolConstructionError::DependencyOutOfBounds { interface, dependency } => (
            DiagnosticKind::InterfaceDependencyReferenceInvalid,
            vec![DiagnosticArg::interface_record_index(dependency.raw())],
            Some(interface),
            None,
        ),
        ImportedSymbolConstructionError::MissingDependencySymbol { importing, package, key } => (
            DiagnosticKind::InterfaceDependencySymbolMissing,
            vec![
                DiagnosticArg::expected_package_identity(bray_diagnostics::DiagnosticName::of(&package)),
                DiagnosticArg::interface_symbol_identity(diagnostic_external_symbol_identity(&key)),
            ],
            Some(importing),
            None,
        ),
        ImportedSymbolConstructionError::CompilerKnownExportTarget { importing, key } => (
            DiagnosticKind::InterfaceCompilerDeclarationExported,
            vec![DiagnosticArg::interface_symbol_identity(
                bray_symbols::diagnostic_symbol_identity(&key),
            )],
            Some(importing),
            None,
        ),
        ImportedSymbolConstructionError::Symbols(ImportedSymbolSkeletonBuildError::SymbolCapacityExceeded {
            actual,
            maximum,
        }) => (
            DiagnosticKind::InterfaceSymbolCapacityExceeded,
            vec![
                DiagnosticArg::actual_package_identity(bray_diagnostics::DiagnosticName::of(&package)),
                DiagnosticArg::interface_limit(DiagnosticInterfaceLimit::CompilationSymbolCount),
                DiagnosticArg::actual_count(actual),
                DiagnosticArg::maximum_count(maximum),
            ],
            None,
            None,
        ),
        ImportedSymbolConstructionError::Symbols(error) => {
            let (primary, related) = interface_symbol_graph_context(&error);

            (
                DiagnosticKind::InterfaceSymbolGraphInvalid,
                vec![DiagnosticArg::interface_symbol_graph_problem(
                    interface_symbol_graph_problem(error),
                )],
                primary,
                related,
            )
        }
    };

    let diagnostic = args.into_iter().fold(
        Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error),
        Diagnostic::with_arg,
    );

    (diagnostic, primary, related)
}

fn interface_symbol_graph_context(
    error: &bray_symbols::ImportedSymbolSkeletonBuildError,
) -> (Option<ImportedInterfaceId>, Option<ImportedInterfaceId>) {
    use bray_symbols::ImportedSymbolSkeletonBuildError as Error;

    match error {
        Error::DuplicateInterface(interface)
        | Error::RelationshipSymbolOutOfBounds { interface, .. }
        | Error::LookupOwnerOutOfBounds { interface, .. } => (Some(*interface), None),
        Error::DuplicateExternalKey { first, duplicate, .. } => (Some(*duplicate), Some(*first)),
        _ => (None, None),
    }
}

fn interface_symbol_graph_problem(
    error: bray_symbols::ImportedSymbolSkeletonBuildError,
) -> DiagnosticInterfaceSymbolGraphProblem {
    use bray_symbols::ImportedSymbolSkeletonBuildError as Error;

    match error {
        Error::DuplicateInterface(interface) => {
            DiagnosticInterfaceSymbolGraphProblem::DuplicateInterface(interface.raw())
        }
        Error::DuplicatePackage(package) => {
            DiagnosticInterfaceSymbolGraphProblem::DuplicatePackage(bray_diagnostics::DiagnosticName::of(&package))
        }
        Error::SymbolCapacityExceeded { actual, maximum } => {
            DiagnosticInterfaceSymbolGraphProblem::SymbolCapacityExceeded { actual, maximum }
        }
        Error::DuplicateExternalKey { key, .. } => {
            DiagnosticInterfaceSymbolGraphProblem::DuplicateExternalIdentity(diagnostic_external_symbol_identity(&key))
        }
        Error::RelationshipSymbolOutOfBounds { interface, symbol } => {
            DiagnosticInterfaceSymbolGraphProblem::RelationshipSymbolOutOfBounds {
                interface: interface.raw(),
                symbol: symbol.raw(),
            }
        }
        Error::InvalidRelationshipKinds { relationship, owner, member } => {
            DiagnosticInterfaceSymbolGraphProblem::InvalidRelationshipKinds {
                relationship: bray_symbols::diagnostic_symbol_relationship_kind(relationship),
                owner: diagnostic_symbol_kind(owner),
                member: diagnostic_symbol_kind(member),
            }
        }
        Error::RelationshipContainmentMismatch { owner, member } => {
            DiagnosticInterfaceSymbolGraphProblem::RelationshipContainmentMismatch {
                owner: owner.symbol_id().raw(),
                member: member.symbol_id().raw(),
            }
        }
        Error::NonCanonicalRelationshipOrdinal { relationship, owner, expected, actual } => {
            DiagnosticInterfaceSymbolGraphProblem::NonCanonicalRelationshipOrdinal {
                relationship: bray_symbols::diagnostic_symbol_relationship_kind(relationship),
                owner: owner.symbol_id().raw(),
                expected,
                actual,
            }
        }
        Error::MissingContainment(symbol) => DiagnosticInterfaceSymbolGraphProblem::MissingContainment {
            symbol: symbol.symbol_id().raw(),
            kind: diagnostic_symbol_kind(symbol.kind()),
        },
        Error::DuplicateContainment(symbol) => DiagnosticInterfaceSymbolGraphProblem::DuplicateContainment {
            symbol: symbol.symbol_id().raw(),
            kind: diagnostic_symbol_kind(symbol.kind()),
        },
        Error::LookupOwnerOutOfBounds { interface, owner } => {
            DiagnosticInterfaceSymbolGraphProblem::LookupOwnerOutOfBounds {
                interface: interface.raw(),
                owner: owner.raw(),
            }
        }
        Error::InvalidLookupOwner(owner) => DiagnosticInterfaceSymbolGraphProblem::InvalidLookupOwner {
            owner: owner.symbol_id().raw(),
            kind: diagnostic_symbol_kind(owner.kind()),
        },
        Error::MissingLookupTarget(key) => {
            DiagnosticInterfaceSymbolGraphProblem::MissingLookupTarget(diagnostic_external_symbol_identity(&key))
        }
        Error::DuplicateLookupName { owner, name } => DiagnosticInterfaceSymbolGraphProblem::DuplicateLookupName {
            owner: owner.symbol_id().raw(),
            name: bray_diagnostics::DiagnosticName::of(&name),
        },
        Error::UnsupportedSymbolKind(kind) => {
            DiagnosticInterfaceSymbolGraphProblem::UnsupportedSymbolKind(diagnostic_symbol_kind(kind))
        }
        Error::InvalidRecordRelationships(symbol) => {
            DiagnosticInterfaceSymbolGraphProblem::InvalidRecordRelationships {
                symbol: symbol.symbol_id().raw(),
                kind: diagnostic_symbol_kind(symbol.kind()),
            }
        }
    }
}

fn semantic_content_problem(error: SemanticValueStoreError) -> DiagnosticSemanticContentProblem {
    match error {
        SemanticValueStoreError::CapacityExhausted { kind } => {
            DiagnosticSemanticContentProblem::CapacityExhausted { value_kind: diagnostic_semantic_value_kind(kind) }
        }
    }
}

fn diagnostic_semantic_value_kind(kind: SemanticValueKind) -> DiagnosticSemanticValueKind {
    match kind {
        SemanticValueKind::Type => DiagnosticSemanticValueKind::Type,
        SemanticValueKind::ConstantValue => DiagnosticSemanticValueKind::ConstantValue,
        SemanticValueKind::ConstantTerm => DiagnosticSemanticValueKind::ConstantTerm,
        SemanticValueKind::GenericSubstitution => DiagnosticSemanticValueKind::GenericSubstitution,
        SemanticValueKind::TraitApplication => DiagnosticSemanticValueKind::TraitApplication,
        SemanticValueKind::CallableInstance => DiagnosticSemanticValueKind::CallableInstance,
        SemanticValueKind::ImplementationInstance => DiagnosticSemanticValueKind::ImplementationInstance,
        SemanticValueKind::StaticReference => DiagnosticSemanticValueKind::StaticReference,
        SemanticValueKind::DependencyContractTemplate => DiagnosticSemanticValueKind::DependencyContractTemplate,
    }
}

fn substitution_problem(error: GenericSubstitutionShapeError) -> DiagnosticInterfaceSemanticProblem {
    const fn argument_kind(kind: GenericArgumentKind) -> DiagnosticGenericArgumentKind {
        match kind {
            GenericArgumentKind::Type => DiagnosticGenericArgumentKind::Type,
            GenericArgumentKind::Constant => DiagnosticGenericArgumentKind::Constant,
        }
    }

    match error {
        GenericSubstitutionShapeError::ArgumentCountMismatch { parameter_count, argument_count } => {
            DiagnosticInterfaceSemanticProblem::SubstitutionArgumentCount {
                parameters: parameter_count as u64,
                arguments: argument_count as u64,
            }
        }
        GenericSubstitutionShapeError::ArgumentKindMismatch { ordinal, expected, actual } => {
            DiagnosticInterfaceSemanticProblem::SubstitutionArgumentKind {
                ordinal,
                expected: argument_kind(expected),
                actual: argument_kind(actual),
            }
        }
        GenericSubstitutionShapeError::OrdinalOverflow => {
            DiagnosticInterfaceSemanticProblem::SubstitutionOrdinalOverflow
        }
    }
}

pub(super) fn semantic_content_diagnostics(
    error: InterfaceSemanticInternError,
    input: &DependencyInterfaceInput,
) -> DiagnosticBag {
    contextual_interface_diagnostic(semantic_content_diagnostic(error), input)
}

/// Builds the diagnostic for decoded semantic content without its dependency context.
pub(super) fn semantic_content_diagnostic(error: InterfaceSemanticInternError) -> Diagnostic {
    let (kind, problem) = match error {
        InterfaceSemanticInternError::UnresolvedSymbol(reference) => (
            DiagnosticKind::InterfaceSemanticSymbolUnresolved,
            DiagnosticInterfaceSemanticProblem::UnresolvedSymbol(diagnostic_interface_symbol_reference(&reference)),
        ),
        InterfaceSemanticInternError::InvalidSymbolKind(reference) => (
            DiagnosticKind::InterfaceSemanticSymbolKindInvalid,
            DiagnosticInterfaceSemanticProblem::InvalidSymbolKind(diagnostic_interface_symbol_reference(&reference)),
        ),
        InterfaceSemanticInternError::UnresolvedValueGraph => (
            DiagnosticKind::InterfaceSemanticValueGraphInvalid,
            DiagnosticInterfaceSemanticProblem::UnresolvedValueGraph,
        ),
        InterfaceSemanticInternError::InvalidSubstitution(error) => {
            (DiagnosticKind::InterfaceSemanticValueInvalid, substitution_problem(error))
        }
        InterfaceSemanticInternError::ConflictingCoherenceParticipant => (
            DiagnosticKind::InterfaceSemanticValueInvalid,
            DiagnosticInterfaceSemanticProblem::ConflictingCoherenceParticipant,
        ),
        InterfaceSemanticInternError::SemanticStore(error) => (
            DiagnosticKind::InterfaceSemanticValueInvalid,
            DiagnosticInterfaceSemanticProblem::SemanticContent(semantic_content_problem(error)),
        ),
    };

    Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
        .with_arg(DiagnosticArg::interface_semantic_problem(problem))
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticArg, DiagnosticGenericArgumentKind, DiagnosticInterfaceLimit, DiagnosticInterfaceSemanticProblem,
        DiagnosticKind,
    };
    use bray_package_interface::{
        DependencyInterfaceId, ImportedSymbolConstructionError, InterfaceContentHash, InterfaceSemanticInternError,
        InterfaceSymbolReference,
    };
    use bray_source::{SourceId, SourceSpan, TextSize};
    use bray_symbols::{
        ExternalSymbolKey, GenericArgumentKind, GenericSubstitutionShapeError, ImportedInterfaceId,
        ImportedSymbolSkeletonBuildError, InterfaceSymbolId, SemanticValueKind, SemanticValueStoreError, SymbolId,
        SymbolKey, SymbolKind,
    };

    use super::super::query::tests::{compilation, dependency, package, product};

    #[test]
    fn compiler_identity_capacity_diagnostics_preserve_owner_category_and_bounds() {
        let compilation = compilation([]);

        let interface_capacity = super::dependency_graph_capacity_diagnostics(
            &compilation,
            DiagnosticInterfaceLimit::LoadedInterfaceCount,
            ImportedInterfaceId::CAPACITY + 1,
            ImportedInterfaceId::CAPACITY,
        );

        let interface_diagnostic = bray_testing::single_diagnostic(&interface_capacity);

        assert_eq!(
            interface_diagnostic.args(),
            [
                DiagnosticArg::actual_package_identity(bray_testing::diagnostic_name("example.current")),
                DiagnosticArg::interface_limit(DiagnosticInterfaceLimit::LoadedInterfaceCount),
                DiagnosticArg::actual_count(ImportedInterfaceId::CAPACITY + 1),
                DiagnosticArg::maximum_count(ImportedInterfaceId::CAPACITY),
            ]
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &interface_capacity,
            DiagnosticKind::InterfaceSymbolCapacityExceeded,
        );

        let symbol_capacity = super::dependency_graph_capacity_diagnostics(
            &compilation,
            DiagnosticInterfaceLimit::CompilationSymbolCount,
            SymbolId::CAPACITY + 7,
            SymbolId::CAPACITY,
        );

        let symbol_diagnostic = bray_testing::single_diagnostic(&symbol_capacity);

        assert_eq!(
            symbol_diagnostic.args(),
            [
                DiagnosticArg::actual_package_identity(bray_testing::diagnostic_name("example.current")),
                DiagnosticArg::interface_limit(DiagnosticInterfaceLimit::CompilationSymbolCount,),
                DiagnosticArg::actual_count(SymbolId::CAPACITY + 7),
                DiagnosticArg::maximum_count(SymbolId::CAPACITY),
            ]
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &symbol_capacity,
            DiagnosticKind::InterfaceSymbolCapacityExceeded,
        );
    }

    #[test]
    fn imported_symbol_construction_failures_preserve_owners_and_exact_causes() {
        let alpha = dependency("example.alpha", "main")
            .with_dependency_span(SourceSpan::empty(SourceId::new(1), TextSize::new(1)));

        let beta = dependency("example.beta", "main")
            .with_dependency_span(SourceSpan::empty(SourceId::new(1), TextSize::new(2)));

        let compilation = compilation([alpha, beta]);
        let first = ImportedInterfaceId::new(0);
        let duplicate = ImportedInterfaceId::new(1);

        let duplicate_package = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::DuplicatePackage {
                package: package("example.shared"),
                first,
                duplicate,
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(&duplicate_package, DiagnosticKind::InterfaceDuplicatePackage);

        assert_eq!(bray_testing::single_diagnostic(&duplicate_package).related_locations().len(), 1);

        let missing_dependency = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::MissingDependency {
                importing: first,
                package: package("example.missing"),
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &missing_dependency,
            DiagnosticKind::InterfaceMissingDependency,
        );

        let product_mismatch = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::DependencyProductMismatch {
                package: package("example.beta"),
                importing: first,
                expected: product("library"),
                actual: product("main"),
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &product_mismatch,
            DiagnosticKind::InterfaceDependencyProductMismatch,
        );

        let content_mismatch = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::DependencyContentMismatch {
                package: package("example.beta"),
                importing: first,
                expected: InterfaceContentHash::from_bytes([1; 32]),
                actual: InterfaceContentHash::from_bytes([2; 32]),
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &content_mismatch,
            DiagnosticKind::InterfaceDependencyContentMismatch,
        );

        let symbol_reference = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::SymbolOutOfBounds {
                interface: first,
                symbol: InterfaceSymbolId::new(27),
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &symbol_reference,
            DiagnosticKind::InterfaceSymbolReferenceInvalid,
        );

        let dependency_reference = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::DependencyOutOfBounds {
                interface: first,
                dependency: DependencyInterfaceId::new(8),
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &dependency_reference,
            DiagnosticKind::InterfaceDependencyReferenceInvalid,
        );

        let external = ExternalSymbolKey::package(package("example.missing"));

        let missing_symbol = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::MissingDependencySymbol {
                importing: first,
                package: package("example.missing"),
                key: external.clone(),
            },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &missing_symbol,
            DiagnosticKind::InterfaceDependencySymbolMissing,
        );

        let compiler_key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("CompilerProvidedFunction")
            .unwrap_or_else(|| panic!("test compiler-known key must be valid"));

        let compiler_symbol = SymbolKey::compiler_known_declaration(compiler_key, SymbolKind::Function)
            .unwrap_or_else(|| panic!("test compiler-known function key must be valid"));

        let compiler_export = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::CompilerKnownExportTarget { importing: first, key: compiler_symbol },
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &compiler_export,
            DiagnosticKind::InterfaceCompilerDeclarationExported,
        );

        let invalid_graph = super::dependency_graph_diagnostics(
            &compilation,
            ImportedSymbolConstructionError::Symbols(ImportedSymbolSkeletonBuildError::DuplicateExternalKey {
                key: external,
                first,
                duplicate,
            }),
        );

        bray_testing::assert_goal_state_diagnostic_kind(&invalid_graph, DiagnosticKind::InterfaceSymbolGraphInvalid);

        assert_eq!(bray_testing::single_diagnostic(&invalid_graph).related_locations().len(), 1);
    }

    #[test]
    fn imported_semantic_failures_preserve_artifact_owner_and_nested_cause() {
        let input = dependency("example.alpha", "main")
            .with_dependency_span(SourceSpan::empty(SourceId::new(1), TextSize::new(3)));

        let unresolved = super::semantic_content_diagnostics(
            InterfaceSemanticInternError::UnresolvedSymbol(InterfaceSymbolReference::Local(InterfaceSymbolId::new(7))),
            &input,
        );

        bray_testing::assert_goal_state_diagnostic_kind(&unresolved, DiagnosticKind::InterfaceSemanticSymbolUnresolved);

        let invalid_kind = super::semantic_content_diagnostics(
            InterfaceSemanticInternError::InvalidSymbolKind(InterfaceSymbolReference::Local(InterfaceSymbolId::new(8))),
            &input,
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            &invalid_kind,
            DiagnosticKind::InterfaceSemanticSymbolKindInvalid,
        );

        let value_graph =
            super::semantic_content_diagnostics(InterfaceSemanticInternError::UnresolvedValueGraph, &input);

        bray_testing::assert_goal_state_diagnostic_kind(
            &value_graph,
            DiagnosticKind::InterfaceSemanticValueGraphInvalid,
        );

        let semantic_value = super::semantic_content_diagnostics(
            InterfaceSemanticInternError::SemanticStore(SemanticValueStoreError::CapacityExhausted {
                kind: SemanticValueKind::Type,
            }),
            &input,
        );

        bray_testing::assert_goal_state_diagnostic_kind(&semantic_value, DiagnosticKind::InterfaceSemanticValueInvalid);
    }

    #[test]
    fn substitution_and_coherence_failures_keep_their_exact_cause() {
        let input = dependency("example.alpha", "main");

        let cases = [
            (
                InterfaceSemanticInternError::InvalidSubstitution(
                    GenericSubstitutionShapeError::ArgumentKindMismatch {
                        ordinal: 1,
                        expected: GenericArgumentKind::Type,
                        actual: GenericArgumentKind::Constant,
                    },
                ),
                DiagnosticInterfaceSemanticProblem::SubstitutionArgumentKind {
                    ordinal: 1,
                    expected: DiagnosticGenericArgumentKind::Type,
                    actual: DiagnosticGenericArgumentKind::Constant,
                },
            ),
            (
                InterfaceSemanticInternError::InvalidSubstitution(
                    GenericSubstitutionShapeError::ArgumentCountMismatch { parameter_count: 2, argument_count: 1 },
                ),
                DiagnosticInterfaceSemanticProblem::SubstitutionArgumentCount { parameters: 2, arguments: 1 },
            ),
            (
                InterfaceSemanticInternError::ConflictingCoherenceParticipant,
                DiagnosticInterfaceSemanticProblem::ConflictingCoherenceParticipant,
            ),
        ];

        for (error, problem) in cases {
            let diagnostics = super::semantic_content_diagnostics(error, &input);

            bray_testing::assert_goal_state_diagnostic_kind(
                &diagnostics,
                DiagnosticKind::InterfaceSemanticValueInvalid,
            );

            assert!(
                bray_testing::single_diagnostic(&diagnostics)
                    .args()
                    .contains(&DiagnosticArg::interface_semantic_problem(problem.clone())),
                "the diagnostic must carry {problem:?}"
            );
        }
    }
}
