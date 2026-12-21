use super::super::{
    DiagnosticInterfaceSymbolIdentityJson, DiagnosticOutputSinkJson, interface_symbol_graph_problem_json,
};

use super::failure::{
    DiagnosticEmissionFieldJson, DiagnosticEmissionFieldValueJson, artifact_field, count_field, digest_field, field,
    text_field,
};
use super::foreign_query::foreign_query_failure_context;
use super::product_query::product_query_failure_context;

pub(super) fn planning_failure_context(
    failure: &bray_diagnostics::DiagnosticEmissionPlanningFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticEmissionPlanningFailure as Failure;

    match failure {
        Failure::ProductArtifactMismatch { product, artifact } => vec![
            field("product_kind", DiagnosticEmissionFieldValueJson::ProductKind(product.as_str())),
            field(
                "artifact_kind",
                DiagnosticEmissionFieldValueJson::ArtifactKind(artifact.as_str()),
            ),
        ],
        Failure::PackageInterfaceProductMismatch { expected, actual } => {
            vec![
                text_field("expected_product", expected),
                text_field("actual_product", actual),
            ]
        }
        Failure::UnsupportedBackendTarget(target) => vec![text_field("target", target)],
        Failure::UnsupportedBackendArtifact(artifact)
        | Failure::MissingSerializationArtifact(artifact)
        | Failure::MissingOutputName(artifact)
        | Failure::InvalidGeneratedFileName(artifact)
        | Failure::ExplicitOutputSuffixMismatch(artifact)
        | Failure::ArtifactOrdinalOverflow(artifact) => {
            vec![field(
                "artifact_kind",
                DiagnosticEmissionFieldValueJson::ArtifactKind(artifact.as_str()),
            )]
        }
        Failure::UnsupportedDebugInformation(mode) => {
            vec![field(
                "debug_information",
                DiagnosticEmissionFieldValueJson::DebugInformationMode(mode.as_str()),
            )]
        }
        Failure::UnsupportedDebugOutput(mode) => {
            vec![field(
                "debug_output",
                DiagnosticEmissionFieldValueJson::DebugOutputMode(mode.as_str()),
            )]
        }
        Failure::UnsupportedAssemblySyntax(syntax) => {
            vec![field(
                "assembly_syntax",
                DiagnosticEmissionFieldValueJson::AssemblySyntax(syntax.as_str()),
            )]
        }
        Failure::InvalidDebugOutput { information, output } => vec![
            field(
                "debug_information",
                DiagnosticEmissionFieldValueJson::DebugInformationMode(information.as_str()),
            ),
            field(
                "debug_output",
                DiagnosticEmissionFieldValueJson::DebugOutputMode(output.as_str()),
            ),
        ],
        Failure::OutputCollision(sink) => vec![field(
            "output_sink",
            DiagnosticEmissionFieldValueJson::OutputSink(DiagnosticOutputSinkJson::from_sink(sink)),
        )],
        Failure::MissingPackageInterfaceArtifact
        | Failure::MissingTestCatalogArtifact
        | Failure::UnexpectedPackageInterfaceArtifact
        | Failure::MissingLinkedProduct
        | Failure::MultipleLinkedProducts
        | Failure::LinkedCompanionRequirementMismatch
        | Failure::MissingBackend
        | Failure::MissingCodegenUnits
        | Failure::MissingRequiredDebugCompanion
        | Failure::UnexpectedDebugCompanion
        | Failure::MissingLinkableArtifact
        | Failure::InvalidProductName
        | Failure::MultipleArtifactsForSingleSink
        | Failure::MissingExplicitFileName
        | Failure::InvalidExplicitFileName
        | Failure::ManagedProductDestinationRequired => Vec::new(),
    }
}

pub(super) fn package_interface_failure_context(
    failure: &bray_diagnostics::DiagnosticPackageInterfaceFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticPackageInterfaceFailure as Failure;

    match failure {
        Failure::InvalidCompilationCause { context, presented_values, .. } => {
            let mut fields = diagnostic_failure_context(context);

            fields.extend(diagnostic_presented_values(presented_values));

            fields
        }
        Failure::SemanticValueStoreCreate => Vec::new(),
        Failure::SemanticValue(failure) => semantic_value_failure_context(*failure),
        Failure::RecoveredPublicSymbol(kind) => vec![text_field("symbol_kind", kind.as_str())],
        Failure::ConstantCallableEvaluation { declaration, cause }
        | Failure::ExecutableTemplateEvaluation { declaration, cause } => {
            let mut context = vec![interface_symbol_identity_field("declaration", declaration)];

            context.extend(evaluation_failure_context(cause));

            context
        }
        Failure::DeclarationDiscoveryFailure { cause, cycle } => {
            let mut context = evaluation_failure_context(cause);

            if !cycle.is_empty() {
                context.push(field(
                    "query_cycle",
                    DiagnosticEmissionFieldValueJson::TextList(cycle.iter().map(|step| (*step).to_owned()).collect()),
                ));
            }

            context
        }
        Failure::Unavailable | Failure::ImplementationContentTooLarge => Vec::new(),
    }
}

pub(super) fn evaluation_failure_context(
    failure: &bray_diagnostics::DiagnosticEmissionEvaluationFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticEmissionEvaluationFailure as Failure;

    match failure {
        Failure::Cycle(failure) => {
            let mut context = vec![text_field("cause", failure.reason())];

            context.extend(diagnostic_failure_context(failure.context()));

            context
        }
        Failure::Runtime(failure) => fact_runtime_failure_context(failure),
        Failure::SemanticQuery(failure) => {
            let mut context = vec![text_field("category", failure.reason().category())];

            context.extend(diagnostic_failure_context(failure.context()));
            context.extend(diagnostic_presented_values(failure.presented_values()));

            context
        }
        Failure::SemanticValue(failure) => semantic_value_failure_context(*failure),
        Failure::Binding(failure) => match failure.semantic_value_failure() {
            Some(failure) => semantic_value_failure_context(failure),
            None => diagnostic_failure_context(failure.context()),
        },
        Failure::Product(failure) => product_query_failure_context(failure),
        Failure::Foreign(failure) => foreign_query_failure_context(failure),
        Failure::Cancelled | Failure::MirCapacity | Failure::SemanticValueStoreCreate => {
            vec![text_field("cause", failure.as_str())]
        }
    }
}

// rust-style: allow(reserved-word, reason = "a failure of the query system itself")
pub(in crate::output::diagnostic::json) fn fact_runtime_failure_context(
    failure: &bray_diagnostics::DiagnosticFactRuntimeFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    diagnostic_failure_context(failure.context())
}

pub(in crate::output::diagnostic::json) fn diagnostic_failure_context(
    context: &[bray_diagnostics::DiagnosticFailureField],
) -> Vec<DiagnosticEmissionFieldJson> {
    context
        .iter()
        .map(|diagnostic_field| {
            let value = match diagnostic_field.value() {
                bray_diagnostics::DiagnosticFailureValue::ArtifactDigest(value) => {
                    DiagnosticEmissionFieldValueJson::ArtifactDigest(
                        super::super::DiagnosticArtifactDigestJson::from_digest(value),
                    )
                }
                bray_diagnostics::DiagnosticFailureValue::Boolean(value) => {
                    DiagnosticEmissionFieldValueJson::Boolean(*value)
                }
                bray_diagnostics::DiagnosticFailureValue::Count(value) => {
                    DiagnosticEmissionFieldValueJson::Count(*value)
                }
                bray_diagnostics::DiagnosticFailureValue::Identity(value) => {
                    DiagnosticEmissionFieldValueJson::Identity(bray_base::lowercase_hex(value))
                }
                bray_diagnostics::DiagnosticFailureValue::IdentityList(values) => {
                    DiagnosticEmissionFieldValueJson::IdentityList(
                        values.iter().map(|value| bray_base::lowercase_hex(value)).collect(),
                    )
                }
                bray_diagnostics::DiagnosticFailureValue::Evaluation(value) => {
                    DiagnosticEmissionFieldValueJson::Evaluation(Box::new(
                        super::failure::DiagnosticEmissionFailureJson::from_failure(
                            &bray_diagnostics::DiagnosticEmissionFailure::Evaluation((**value).clone()),
                        ),
                    ))
                }
                bray_diagnostics::DiagnosticFailureValue::ExternalToolExit(value) => {
                    DiagnosticEmissionFieldValueJson::ExternalToolExit(
                        super::super::DiagnosticExternalToolExitJson::from_exit(value),
                    )
                }
                bray_diagnostics::DiagnosticFailureValue::InterfaceSymbolIdentity(value) => {
                    DiagnosticEmissionFieldValueJson::InterfaceSymbolIdentity(
                        DiagnosticInterfaceSymbolIdentityJson::from_identity(value),
                    )
                }
                bray_diagnostics::DiagnosticFailureValue::InterfaceSymbolGraphProblem(value) => {
                    DiagnosticEmissionFieldValueJson::InterfaceSymbolGraphProblem(interface_symbol_graph_problem_json(
                        value,
                    ))
                }
                bray_diagnostics::DiagnosticFailureValue::IoErrorKind(value) => {
                    DiagnosticEmissionFieldValueJson::IoErrorKind(value.as_str())
                }
                bray_diagnostics::DiagnosticFailureValue::Natural(value) => {
                    DiagnosticEmissionFieldValueJson::Natural(value.to_string())
                }
                bray_diagnostics::DiagnosticFailureValue::Path(value) => {
                    DiagnosticEmissionFieldValueJson::Path(super::super::DiagnosticPathJson::from_path(value))
                }
                bray_diagnostics::DiagnosticFailureValue::Signed(value) => {
                    DiagnosticEmissionFieldValueJson::Signed(*value)
                }
                bray_diagnostics::DiagnosticFailureValue::Key(value) => {
                    DiagnosticEmissionFieldValueJson::Text((*value).to_owned())
                }
                bray_diagnostics::DiagnosticFailureValue::Name(value) => {
                    DiagnosticEmissionFieldValueJson::Text(value.into())
                }
                bray_diagnostics::DiagnosticFailureValue::KeyList(values) => {
                    DiagnosticEmissionFieldValueJson::TextList(values.iter().map(|value| (*value).to_owned()).collect())
                }
                bray_diagnostics::DiagnosticFailureValue::NaturalList(values) => {
                    DiagnosticEmissionFieldValueJson::NaturalList(values.iter().map(ToString::to_string).collect())
                }
                bray_diagnostics::DiagnosticFailureValue::NameList(values) => {
                    DiagnosticEmissionFieldValueJson::TextList(values.iter().map(String::from).collect())
                }
                bray_diagnostics::DiagnosticFailureValue::Foreign(value) => {
                    DiagnosticEmissionFieldValueJson::Foreign(value.into())
                }
            };

            field(diagnostic_field.name(), value)
        })
        .collect()
}

/// Serializes the values that a failure message presents, under their stable names.
pub(in crate::output::diagnostic::json) fn diagnostic_presented_values(
    presented_values: &[bray_diagnostics::DiagnosticPresentedValue],
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticPresentedValue as Value;

    presented_values
        .iter()
        .flat_map(|presented| {
            let value = match presented {
                Value::HostReport(report) | Value::BackendReport(report) => {
                    DiagnosticEmissionFieldValueJson::Foreign(report.into())
                }
                Value::ActualValue(value) | Value::SupportedLimit(value) | Value::SourceBytes(value) => {
                    DiagnosticEmissionFieldValueJson::Natural(value.to_string())
                }
                Value::RequestedProduct(name) | Value::LoadedPackage(name) => {
                    DiagnosticEmissionFieldValueJson::Text(name.into())
                }
                Value::LoadedProductKind(kind) => DiagnosticEmissionFieldValueJson::Text(kind.as_str().to_owned()),
                Value::ExpectedVariadic(value)
                | Value::ActualVariadic(value)
                | Value::ExpectedPanicReportContext(value)
                | Value::ActualPanicReportContext(value) => DiagnosticEmissionFieldValueJson::Boolean(*value),
                Value::ExpectedParameters(values) | Value::ActualParameters(values) => {
                    DiagnosticEmissionFieldValueJson::IdentityList(
                        values.iter().map(|value| bray_base::lowercase_hex(value)).collect(),
                    )
                }
                Value::CodegenLimit(limit) => return codegen_limit_fields(*limit),
                Value::InterfaceValidation(failure) => DiagnosticEmissionFieldValueJson::InterfaceValidationFailure(
                    super::super::interface_validation_failure_json(failure),
                ),
                Value::RuntimeRole(role) => DiagnosticEmissionFieldValueJson::Text(role.as_str().to_owned()),
                Value::FrameOperation(operation) => {
                    DiagnosticEmissionFieldValueJson::Text(operation.as_str().to_owned())
                }
                Value::RuntimeCapability(capability) => {
                    DiagnosticEmissionFieldValueJson::Text(capability.as_str().to_owned())
                }
                Value::PlatformRole(role) => {
                    DiagnosticEmissionFieldValueJson::Text(role.structured_output_source().to_owned())
                }
                Value::FirstRole(role) | Value::DuplicateRole(role) => {
                    DiagnosticEmissionFieldValueJson::Text(match role {
                        bray_diagnostics::DiagnosticSourceRole::Runtime(role) => role.as_str().to_owned(),
                        bray_diagnostics::DiagnosticSourceRole::Platform(role) => {
                            role.structured_output_source().to_owned()
                        }
                    })
                }
            };

            vec![field(presented.key(), value)]
        })
        .collect()
}

/// Serializes the exact limit that stopped native code generation as named fields.
pub(in crate::output::diagnostic::json) fn codegen_limit_fields(
    limit: bray_diagnostics::DiagnosticCodegenLimit,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticCodegenLimit as Limit;

    match limit {
        Limit::TargetValue { constraint, actual } => vec![
            text_field("constraint", constraint.as_str()),
            field("actual", DiagnosticEmissionFieldValueJson::Natural(actual.to_string())),
        ],
        Limit::Resource { resource, actual } => vec![
            text_field("resource", resource.as_str()),
            field("actual", DiagnosticEmissionFieldValueJson::Natural(actual.to_string())),
        ],
        Limit::ArtifactContent { artifact, problem } => vec![
            text_field("artifact_kind", artifact.as_str()),
            text_field("cause", problem.as_str()),
        ],
    }
}

pub(in crate::output::diagnostic::json) fn semantic_value_failure_context(
    failure: bray_diagnostics::DiagnosticSemanticValueFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticSemanticValueFailure as Failure;

    let mut context = vec![text_field("cause", failure.as_str())];

    match failure {
        Failure::CapacityExhausted { kind } => {
            context.push(text_field("semantic_value_kind", kind));
        }
    }

    context
}

fn interface_symbol_identity_field(
    name: &'static str,
    identity: &bray_diagnostics::DiagnosticInterfaceSymbolIdentity,
) -> DiagnosticEmissionFieldJson {
    field(
        name,
        DiagnosticEmissionFieldValueJson::InterfaceSymbolIdentity(
            DiagnosticInterfaceSymbolIdentityJson::from_identity(identity),
        ),
    )
}

pub(super) fn codegen_failure_context(
    failure: &bray_diagnostics::DiagnosticEmissionCodegenFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticEmissionCodegenFailure as Failure;

    match failure {
        Failure::Request(unit) | Failure::Generation(unit) => {
            vec![digest_field("codegen_unit", unit)]
        }
        Failure::MergeInvalidContent(artifact) => vec![artifact_field("artifact", *artifact)],
        Failure::MergeReadFailed { artifact, error } => vec![
            artifact_field("artifact", *artifact),
            field("io_error", DiagnosticEmissionFieldValueJson::IoErrorKind(error.as_str())),
        ],
        Failure::MergeLengthMismatch { artifact, expected, actual } => vec![
            artifact_field("artifact", *artifact),
            field("expected_bytes", DiagnosticEmissionFieldValueJson::Count(*expected)),
            field("actual_bytes", DiagnosticEmissionFieldValueJson::Count(*actual)),
        ],
        Failure::MergeDigestMismatch { artifact, expected, actual } => vec![
            artifact_field("artifact", *artifact),
            digest_field("expected_digest", expected),
            digest_field("actual_digest", actual),
        ],
    }
}

pub(super) fn staging_failure_context(
    failure: &bray_diagnostics::DiagnosticEmissionStagingFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticEmissionStagingFailure as Failure;

    match failure {
        Failure::DuplicateContribution(artifact)
        | Failure::MissingContribution(artifact)
        | Failure::InvalidContribution(artifact)
        | Failure::UnexpectedContribution(artifact)
        | Failure::UnsupportedOutput(artifact)
        | Failure::InvalidPath(artifact) => vec![artifact_field("artifact", *artifact)],
        Failure::MissingArtifacts => Vec::new(),
    }
}

pub(super) fn link_plan_failure_context(
    failure: &bray_diagnostics::DiagnosticEmissionLinkPlanFailure,
) -> Vec<DiagnosticEmissionFieldJson> {
    use bray_diagnostics::DiagnosticEmissionLinkPlanFailure as Failure;

    match failure {
        Failure::DuplicateStagedArtifact(artifact)
        | Failure::MissingStagedArtifact(artifact)
        | Failure::UnexpectedStagedArtifact(artifact)
        | Failure::UnsupportedStagedArtifact(artifact)
        | Failure::DuplicateOutputStaging(artifact)
        | Failure::MissingOutputStaging(artifact)
        | Failure::UnexpectedOutputStaging(artifact) => {
            vec![artifact_field("artifact", *artifact)]
        }
        Failure::OutputKindMismatch { artifact, actual } => vec![
            artifact_field("artifact", *artifact),
            field(
                "actual_output_kind",
                DiagnosticEmissionFieldValueJson::LinkedArtifactKind(actual.as_str()),
            ),
        ],
        Failure::InvalidStartupInputKind(kind)
        | Failure::InvalidNativeInputKind(kind)
        | Failure::InvalidTerminationInputKind(kind) => {
            vec![field(
                "input_kind",
                DiagnosticEmissionFieldValueJson::LinkInputKind(kind.as_str()),
            )]
        }
        Failure::DuplicateInput(ordinal) | Failure::UnexpectedStartupInput(ordinal) => {
            vec![count_field("input_ordinal", *ordinal)]
        }
        Failure::DuplicateOutput(ordinal) => vec![count_field("output_ordinal", *ordinal)],
        Failure::OutputPathCollision { first, second } => {
            vec![
                count_field("first_output", *first),
                count_field("second_output", *second),
            ]
        }
        Failure::IncompatibleOutputKind { product, artifact } => vec![
            field(
                "product_kind",
                DiagnosticEmissionFieldValueJson::LinkedProductKind(product.as_str()),
            ),
            field(
                "artifact_kind",
                DiagnosticEmissionFieldValueJson::LinkedArtifactKind(artifact.as_str()),
            ),
        ],
        Failure::InvalidOutputPath(path) => vec![field(
            "path",
            DiagnosticEmissionFieldValueJson::Path(super::super::DiagnosticPathJson::from_path(path)),
        )],
        Failure::MissingLinkedProduct
        | Failure::MissingLinker
        | Failure::UnexpectedLinker
        | Failure::InputOrdinalOverflow
        | Failure::OutputOrdinalOverflow
        | Failure::InputEmptyPath
        | Failure::InputSourceKindMismatch
        | Failure::WholeArchiveRequiresArchive
        | Failure::OutputEmptyPath
        | Failure::MissingInputs
        | Failure::DuplicateSearchPath
        | Failure::MissingRuntimeComponent
        | Failure::UnexpectedRuntimeComponent
        | Failure::RuntimeArtifactMismatch
        | Failure::MissingPrimaryOutput
        | Failure::MultiplePrimaryOutputs
        | Failure::OptionalPrimaryOutput
        | Failure::MissingStartupMode
        | Failure::UnexpectedStartupMode
        | Failure::MissingStartupInput
        | Failure::MissingDebugCompanion
        | Failure::UnexpectedDebugCompanion => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticEmissionEvaluationFailure, DiagnosticEvaluationFailureDetail, DiagnosticFailureField,
        DiagnosticFailureValue, DiagnosticInterfaceSymbolIdentity, DiagnosticPackageInterfaceFailure,
        DiagnosticSemanticValueFailure,
    };

    use super::{diagnostic_failure_context, package_interface_failure_context, semantic_value_failure_context};

    fn package(name: &str) -> DiagnosticInterfaceSymbolIdentity {
        DiagnosticInterfaceSymbolIdentity::Package(bray_testing::diagnostic_name(name))
    }

    #[test]
    fn every_presented_value_serializes_under_its_stable_key() {
        use bray_diagnostics::{
            DiagnosticArtifactContentProblem, DiagnosticArtifactKind, DiagnosticCodegenLimit,
            DiagnosticCodegenResource, DiagnosticForeignText, DiagnosticPresentedValue as Value, DiagnosticProductKind,
            DiagnosticRuntimeRole, DiagnosticSourceRole, DiagnosticTargetConstraint,
        };

        let role = DiagnosticRuntimeRole::AtomicWordWait;

        let presented_values = super::diagnostic_presented_values(&[
            Value::HostReport(DiagnosticForeignText::of(&std::io::Error::other("disk full"))),
            Value::ActualValue(70_000),
            Value::SupportedLimit(65_535),
            Value::SourceBytes(12),
            Value::RequestedProduct(bray_testing::diagnostic_name("example.app")),
            Value::LoadedPackage(bray_testing::diagnostic_name("example")),
            Value::LoadedProductKind(DiagnosticProductKind::Library),
            Value::ExpectedVariadic(false),
            Value::ActualVariadic(true),
            Value::ExpectedPanicReportContext(true),
            Value::ActualPanicReportContext(false),
            Value::ExpectedParameters(Box::new([[1; 32]])),
            Value::ActualParameters(Box::new([])),
            Value::CodegenLimit(DiagnosticCodegenLimit::TargetValue {
                constraint: DiagnosticTargetConstraint::AllocationAlignment,
                actual: 1 << 40,
            }),
            Value::CodegenLimit(DiagnosticCodegenLimit::Resource {
                resource: DiagnosticCodegenResource::StaticArrayLength,
                actual: 5_000_000_000,
            }),
            Value::CodegenLimit(DiagnosticCodegenLimit::ArtifactContent {
                artifact: DiagnosticArtifactKind::RelocatableObject,
                problem: DiagnosticArtifactContentProblem::LengthExceeded,
            }),
            Value::RuntimeRole(role),
            Value::PlatformRole(bray_testing::diagnostic_snippet("bray.thread.spawn")),
            Value::FirstRole(DiagnosticSourceRole::Runtime(role)),
            Value::DuplicateRole(DiagnosticSourceRole::Platform(bray_testing::diagnostic_snippet(
                "bray.thread.spawn",
            ))),
            Value::InterfaceValidation(Box::new(
                bray_diagnostics::DiagnosticInterfaceValidationFailure::UnsupportedFormatRevision {
                    expected: 3,
                    actual: 2,
                },
            )),
        ]);

        let presented_values = serde_json::to_value(presented_values).expect("fixture JSON must serialize");

        assert_eq!(
            presented_values,
            serde_json::json!([
            {"name": "report", "value": {"kind": "foreign", "value": "disk full"}},
            {"name": "actual", "value": {"kind": "natural", "value": "70000"}},
            {"name": "maximum", "value": {"kind": "natural", "value": "65535"}},
            {"name": "source_byte_count", "value": {"kind": "natural", "value": "12"}},
            {"name": "requested_product", "value": {"kind": "text", "value": "example.app"}},
            {"name": "compilation_package", "value": {"kind": "text", "value": "example"}},
            {"name": "compilation_product_kind", "value": {"kind": "text", "value": "library"}},
            {"name": "expected_variadic", "value": {"kind": "boolean", "value": false}},
            {"name": "actual_variadic", "value": {"kind": "boolean", "value": true}},
            {"name": "expected_panic_report_context", "value": {"kind": "boolean", "value": true}},
            {"name": "actual_panic_report_context", "value": {"kind": "boolean", "value": false}},
            {"name": "expected_parameters", "value": {"kind": "identity_list", "value": ["0101010101010101010101010101010101010101010101010101010101010101"]}},
            {"name": "actual_parameters", "value": {"kind": "identity_list", "value": []}},
            {"name": "constraint", "value": {"kind": "text", "value": "allocation_alignment"}},
            {"name": "actual", "value": {"kind": "natural", "value": "1099511627776"}},
            {"name": "resource", "value": {"kind": "text", "value": "static_array_length"}},
            {"name": "actual", "value": {"kind": "natural", "value": "5000000000"}},
            {"name": "artifact_kind", "value": {"kind": "text", "value": "relocatable_object"}},
            {"name": "cause", "value": {"kind": "text", "value": "length_exceeded"}},
            {"name": "runtime_role", "value": {"kind": "text", "value": "atomic_word_wait"}},
            {"name": "platform_role", "value": {"kind": "text", "value": "bray.thread.spawn"}},
            {"name": "first_role", "value": {"kind": "text", "value": "atomic_word_wait"}},
            {"name": "duplicate_role", "value": {"kind": "text", "value": "bray.thread.spawn"}},
            {
                "name": "interface_validation_cause",
                "value": {
                    "kind": "interface_validation_failure",
                    "value": {
                        "reason": "unsupported_format_revision",
                        "context": [
                            {"name": "expected", "value": {"kind": "count", "value": 3}},
                            {"name": "actual", "value": {"kind": "count", "value": 2}},
                        ],
                    },
                },
            },
            ])
        );
    }

    #[test]
    fn evaluation_failure_preserves_its_declaration_and_cause() {
        let context =
            package_interface_failure_context(&DiagnosticPackageInterfaceFailure::ExecutableTemplateEvaluation {
                declaration: package("example.run"),
                cause: DiagnosticEmissionEvaluationFailure::MirCapacity,
            });

        let context = serde_json::to_value(context).expect("fixture JSON must serialize");

        assert_eq!(context[0]["name"], "declaration");
        assert_eq!(context[0]["value"]["value"]["package"], "example.run");
        assert_eq!(context[1]["name"], "cause");
    }

    #[test]
    fn nested_evaluation_failures_serialize_their_exact_context() {
        let context = diagnostic_failure_context(&[DiagnosticFailureField::new(
            "evaluation_cause",
            DiagnosticFailureValue::Evaluation(Box::new(DiagnosticEmissionEvaluationFailure::Cycle(
                DiagnosticEvaluationFailureDetail::new(
                    "missing_owner",
                    [DiagnosticFailureField::new(
                        "owner",
                        DiagnosticFailureValue::Count(29),
                    )],
                ),
            ))),
        )]);

        let context = serde_json::to_value(context)
            .unwrap_or_else(|error| panic!("nested evaluation context should serialize: {error:?}"));

        assert_eq!(context[0]["value"]["value"]["category"], "evaluation");
        assert_eq!(context[0]["value"]["value"]["reason"], "missing_owner");

        assert_eq!(context[0]["value"]["value"]["context"][0]["name"], "cause");

        assert_eq!(context[0]["value"]["value"]["context"][1]["name"], "owner");

        assert_eq!(context[0]["value"]["value"]["context"][1]["value"]["value"], 29);
    }

    #[test]
    fn executable_template_failures_preserve_declaration_and_cause() {
        let context =
            package_interface_failure_context(&DiagnosticPackageInterfaceFailure::ExecutableTemplateEvaluation {
                declaration: package("example.template"),
                cause: DiagnosticEmissionEvaluationFailure::Cycle(DiagnosticEvaluationFailureDetail::new("cycle", [])),
            });

        let context = serde_json::to_value(context)
            .unwrap_or_else(|error| panic!("diagnostic context should serialize: {error:?}"));

        assert_eq!(context[0]["name"], "declaration");
        assert_eq!(context[0]["value"]["value"]["package"], "example.template");
        assert_eq!(context[1]["name"], "cause");
        assert_eq!(context[1]["value"]["value"], "cycle");
    }

    #[test]
    fn semantic_value_failures_preserve_capacity_kind() {
        let context = serde_json::to_value(semantic_value_failure_context(
            DiagnosticSemanticValueFailure::CapacityExhausted { kind: "constant_term" },
        ))
        .expect("fixture JSON must serialize");

        assert_eq!(context[0]["value"]["value"], "binding_semantic_value_capacity_exhausted");

        assert_eq!(context[1]["name"], "semantic_value_kind");
        assert_eq!(context[1]["value"]["value"], "constant_term");
    }
}
