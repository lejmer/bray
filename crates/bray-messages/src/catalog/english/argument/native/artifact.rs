use super::super::role::format_english_runtime_role;
use super::super::source::{format_english_artifact_digest, format_english_artifact_kind, format_english_quoted_text};

use super::foreign_query::format_english_foreign_query_failure;
use super::linking::format_english_native_link_input_failure;
use super::product_query::format_english_product_query_failure;
use bray_diagnostics::DiagnosticArtifactDigest;

pub(crate) fn format_artifact_failure(message: &str, artifact: bray_diagnostics::DiagnosticEmissionArtifact) -> String {
    format!(
        "{message}: {} artifact #{}",
        format_english_artifact_kind(artifact.kind()),
        artifact.ordinal(),
    )
}

pub(crate) fn format_unit_failure(message: &str, unit: &DiagnosticArtifactDigest) -> String {
    format!("native-code work item {} {message}", format_english_artifact_digest(unit),)
}

pub(crate) fn format_english_emission_evaluation_failure(
    failure: &bray_diagnostics::DiagnosticEmissionEvaluationFailure,
) -> String {
    use bray_diagnostics::DiagnosticEmissionEvaluationFailure as Failure;

    let message = match failure {
        Failure::Cancelled => "evaluation was cancelled",
        Failure::Cycle(_) => "evaluation encountered a dependency cycle",
        Failure::Runtime(_) => RESOURCE_LIMIT_EXCEEDED,
        Failure::SemanticValueStoreCreate => {
            "process-local semantic-value store identity capacity was exhausted during evaluation"
        }
        Failure::SemanticValue(failure) => {
            return format_english_semantic_value_failure(*failure);
        }
        Failure::Binding(failure) => return format_english_binding_failure(failure),
        Failure::MirCapacity => "an executable-code identity limit was exceeded during evaluation",
        Failure::SemanticQuery(failure) => {
            return format_english_semantic_query_failure(failure);
        }
        Failure::Product(failure) => return format_english_product_query_failure(failure),
        Failure::Foreign(failure) => return format_english_foreign_query_failure(failure),
    };

    message.to_owned()
}

fn format_english_semantic_query_failure(failure: &bray_diagnostics::DiagnosticSemanticQueryFailure) -> String {
    use bray_diagnostics::DiagnosticSemanticQueryReason as Reason;

    let message = match failure.reason() {
        Reason::GenericSubstitutionOrdinalOverflow => {
            "the generic parameter count exceeds the compiler's supported limit"
        }
        Reason::SymbolCapacityExceeded => "the declaration count exceeds the compiler's supported limit",
        Reason::ImportedInterfaceCapacityExceeded => {
            "the compiled dependency count exceeds the compiler's supported limit"
        }
        Reason::CapacityExceeded(data) => {
            return format_failure_detail(
                &format!(
                    "this construct exceeds the supported number of {}",
                    format_english_semantic_data(data)
                ),
                failure.presented_values(),
            );
        }
    };

    format_failure_detail(message, failure.presented_values())
}

pub(crate) fn format_english_native_product_failure(
    kind: &bray_diagnostics::DiagnosticNativeProductFailureKind,
) -> String {
    use bray_diagnostics::DiagnosticNativeProductFailureKind as Kind;

    let message = match kind {
        Kind::CodegenBackendNotSelected => "no native-code generator is selected",
        Kind::MissingRuntime => "the asynchronous product has no selected runtime",
        Kind::MissingStandardLibrary => {
            "this product requires the compiled 'std' package, but no standard-library dependency was supplied"
        }
        Kind::InvalidNativeLinkInput(failure) => {
            return format_english_native_link_input_failure(failure);
        }
        Kind::EvaluationCancelled => "product construction was cancelled",
        Kind::EvaluationCycle(_) => "evaluation encountered a dependency cycle",
        Kind::EvaluationRuntime(_) => RESOURCE_LIMIT_EXCEEDED,
        Kind::EvaluationSemanticValueStoreCreate => {
            "process-local semantic-value store identity capacity was exhausted during product construction"
        }
        Kind::EvaluationSemanticValue(failure) => {
            return format_english_semantic_value_failure(*failure);
        }
        Kind::EvaluationBinding(failure) => {
            return format_english_binding_failure(failure);
        }
        Kind::EvaluationSemanticQuery(failure) => {
            return format_english_semantic_query_failure(failure);
        }
        Kind::EvaluationProduct(failure) => return format_english_product_query_failure(failure),
        Kind::EvaluationForeign(failure) => return format_english_foreign_query_failure(failure),
        Kind::CodegenTargetUnsupportedProfile => "the selected target profile cannot generate native code",
        Kind::NativeResolution(detail) => format_english_native_resolution_reason(detail),
        Kind::RuntimeSelectionIncompatible(detail) => {
            return format_failure_detail(
                format_english_runtime_selection_reason(detail.reason()),
                detail.presented_values(),
            );
        }
        Kind::RuntimeSelectionMissingRoleOwner(detail) => {
            return format_failure_detail(
                "the selected runtime has no owner for a required role",
                detail.presented_values(),
            );
        }
        Kind::RuntimeSelectionMissingCapabilityOwner(detail) => {
            return format_failure_detail(
                "the selected runtime has no owner for a required capability",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendUnsupportedTarget => "the native-code generator does not support the selected target",
        Kind::CodegenBackendUnbuiltTarget(detail) => {
            return format_failure_detail(
                "the native-code generator was built without support for the selected target",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendTargetMachineUnavailable => {
            "the native-code generator could not create a target machine for the selected target"
        }
        Kind::CodegenBackendTargetLimit(detail) => {
            return format_failure_detail(
                "native code generation cannot compile for the selected target",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendUnsupportedArtifact(_) => "native code generation cannot produce a requested artifact",
        Kind::CodegenBackendInvalidConfiguration => "native-code configuration is internally inconsistent",
        Kind::CodegenBackendInvalidConfigurationDetail(detail) => {
            return format_failure_detail(
                "native-code configuration is internally inconsistent",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendArtifactContentLimit(detail) => {
            return format_failure_detail(
                "native code generation cannot produce a requested artifact",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendResourceLimit(detail) => {
            return format_failure_detail(
                "native code generation exceeded an available resource budget",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendLibraryFailure(detail) => {
            return format_failure_detail(
                "backend-library processing failed for valid native-code input",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendToolFailure(_) => "native code generation received an unsuccessful support-program result",
        Kind::CodegenBackendArtifactConstruction(detail) => {
            return format_failure_detail(
                "a requested native artifact could not be constructed",
                detail.presented_values(),
            );
        }
        Kind::CodegenBackendArtifactRead(_) => "native artifact storage could not be read",
        Kind::CodegenBackendUnavailable => "no native-code generator is available",
        Kind::CodegenMirCapacityExceeded => "generated executable code exceeded the compiler implementation capacity",
        Kind::CodegenInvalidAbiMapping(Some(detail)) => {
            return format_runtime_role_abi_failure(detail);
        }
        Kind::CodegenInvalidAbiMapping(None) => "a callable ABI mapping is invalid",
        Kind::CodegenUnsupportedType(_) => "the native-code generator cannot represent a required type",
        Kind::CodegenExactIntegerCapacity { minimum_bits, maximum_bits } => {
            return format!(
                "contract arithmetic needs at least {minimum_bits} bits, exceeding this compiler's {maximum_bits}-bit limit"
            );
        }
        Kind::CodegenLayoutOverflow(_) => "a required type layout exceeds the selected target",
    };

    message.to_owned()
}

const fn format_english_native_resolution_reason(
    detail: &bray_diagnostics::DiagnosticNativeProductFailureDetail<bray_diagnostics::DiagnosticNativeResolutionReason>,
) -> &'static str {
    use bray_diagnostics::DiagnosticNativeResolutionReason as Reason;

    match detail.reason() {
        Reason::VariantConflict => {
            "the selected artifacts disagree about the native implementation of the same library"
        }
        Reason::StaticConflict => {
            "the selected libraries disagree about the cleanup requirements of the same static declaration"
        }
        Reason::StaticAmbiguousOrder => {
            "distinct static instances in the selected libraries have the same cleanup ordering key"
        }
        Reason::StaticMissing => "a selected library requires a static instance whose cleanup provider is absent",
        Reason::StaticLifecycleCycle => "static cleanup dependencies in the selected libraries form a cycle",
        Reason::SymbolUnresolved => "the selected libraries do not define a required native symbol",
        Reason::SymbolDuplicate => "the selected libraries define the same required native symbol more than once",
    }
}

fn format_runtime_role_abi_failure(
    detail: &bray_diagnostics::DiagnosticNativeProductFailureDetail<
        bray_diagnostics::DiagnosticRuntimeRoleSourceReason,
    >,
) -> String {
    use bray_diagnostics::DiagnosticRuntimeRoleSourceReason as Reason;

    let message = match detail.reason() {
        Reason::Binding => "a runtime role source signature does not match the required native ABI",
        Reason::Contract => "a runtime role source function does not satisfy its entry contract",
    };

    format_failure_detail(message, detail.presented_values())
}

fn format_english_source_role(role: &bray_diagnostics::DiagnosticSourceRole) -> String {
    match role {
        bray_diagnostics::DiagnosticSourceRole::Runtime(role) => format_english_runtime_role(*role).to_owned(),
        bray_diagnostics::DiagnosticSourceRole::Platform(role) => format_english_quoted_text(role.bounded()),
    }
}

const RESOURCE_LIMIT_EXCEEDED: &str = "this compilation exceeds a compiler resource limit";

pub(crate) fn format_english_runtime_artifact_problem(
    problem: &bray_diagnostics::DiagnosticRuntimeArtifactProblem,
) -> String {
    use bray_diagnostics::DiagnosticRuntimeArtifactProblem as Problem;

    match problem {
        Problem::MetadataSizeLimitExceeded => "metadata exceeds the size limit".to_owned(),
        Problem::MalformedMetadata(kind) => {
            format!(
                "malformed metadata: found {}",
                super::document::format_english_document_parse_kind(*kind)
            )
        }
        Problem::UnsupportedFormat => "unsupported metadata format".to_owned(),
        Problem::InvalidRuntimeIdentity => "invalid runtime identity".to_owned(),
        Problem::InvalidArtifactIdentity => "invalid artifact identity".to_owned(),
        Problem::InvalidTarget => "invalid target identity".to_owned(),
        Problem::InvalidPanicAbi => "invalid panic ABI identity".to_owned(),
        Problem::UnknownCapability => "unknown runtime capability".to_owned(),
        Problem::UnknownRole => "unknown runtime role".to_owned(),
        Problem::UnknownPlatformService => "unknown native operation".to_owned(),
        Problem::InvalidRoleSymbol => "invalid runtime role symbol".to_owned(),
        Problem::UnknownRoleImplementation => "unknown runtime role implementation".to_owned(),
        Problem::UnknownComponentPurpose => "unknown runtime component purpose".to_owned(),
        Problem::InvalidComponentIdentity => "invalid runtime component identity".to_owned(),
        Problem::InvalidNativeIndexDigest => "invalid runtime native-index digest".to_owned(),
        Problem::DuplicateContractRole(role) => {
            format!("duplicate runtime contract role: {}", format_english_runtime_role(*role))
        }
        Problem::CompilerOwnedRole(role) => {
            format!(
                "the runtime publishes a compiler-owned role: {}",
                format_english_runtime_role(*role)
            )
        }
        Problem::MissingCooperativeExecution => "runtime contract omits cooperative execution".to_owned(),
        Problem::InvalidNativeIndexFileName => "invalid runtime native-index file name".to_owned(),
        Problem::InvalidNativeIndexes => "runtime native indexes do not cover each product category once".to_owned(),
        Problem::InvalidNativeArtifact(cause) => {
            super::standard_library::format_english_native_artifact_problem(*cause)
        }
        Problem::DuplicateComponent(component) => {
            format!("duplicate runtime component `{component}`")
        }
        Problem::UnknownComponentRole(role) => {
            format!(
                "a component claims a runtime role that the runtime contract lacks: {}",
                format_english_runtime_role(*role)
            )
        }
        Problem::UnknownComponentCapability(capability) => {
            format!(
                "a component claims a runtime capability that the runtime contract lacks: {}",
                format_english_runtime_capability(*capability)
            )
        }
        Problem::TestRoleInProductComponent(component) => {
            format!("product component `{component}` claims the test-entry role")
        }
        Problem::MissingRoleOwner { purpose, role } => format!(
            "{} runtime surface has no owner for role: {}",
            format_english_runtime_artifact_purpose(*purpose),
            format_english_runtime_role(*role),
        ),
        Problem::DuplicateRoleOwner { purpose, role } => format!(
            "{} runtime surface has multiple owners for role: {}",
            format_english_runtime_artifact_purpose(*purpose),
            format_english_runtime_role(*role),
        ),
        Problem::MissingCapabilityOwner { purpose, capability } => format!(
            "{} runtime surface has no owner for capability: {}",
            format_english_runtime_artifact_purpose(*purpose),
            format_english_runtime_capability(*capability),
        ),
        Problem::DuplicateCapabilityOwner { purpose, capability } => format!(
            "{} runtime surface has multiple owners for capability: {}",
            format_english_runtime_artifact_purpose(*purpose),
            format_english_runtime_capability(*capability),
        ),
        Problem::DuplicatePlatformServiceOwner { purpose } => format!(
            "the same native operation is provided more than once for {} programs",
            format_english_runtime_artifact_purpose(*purpose),
        ),
        Problem::InvalidNativeTarget => "runtime target has no native representation".to_owned(),
        Problem::IncompatibleIndexTarget => "runtime native index targets another platform".to_owned(),
    }
}

const fn format_english_runtime_artifact_purpose(
    purpose: bray_diagnostics::DiagnosticRuntimeArtifactPurpose,
) -> &'static str {
    match purpose {
        bray_diagnostics::DiagnosticRuntimeArtifactPurpose::Product => "product",
        bray_diagnostics::DiagnosticRuntimeArtifactPurpose::TestRunner => "test-runner",
    }
}

fn format_english_binding_failure(failure: &bray_diagnostics::DiagnosticBindingFailure) -> String {
    if let Some(cause) = failure.semantic_value_failure() {
        return format_english_semantic_value_failure(cause);
    }

    "this declaration exceeds the compiler's expression or local binding limits".to_owned()
}

pub(super) fn format_english_semantic_value_failure(
    failure: bray_diagnostics::DiagnosticSemanticValueFailure,
) -> String {
    String::from(format_english_semantic_value_failure_detail(failure))
}

pub(crate) const fn format_english_semantic_value_failure_detail(
    failure: bray_diagnostics::DiagnosticSemanticValueFailure,
) -> &'static str {
    use bray_diagnostics::DiagnosticSemanticValueFailure as Failure;

    match failure {
        Failure::CapacityExhausted { .. } => {
            "semantic-value capacity was exhausted while retaining data required by this product"
        }
    }
}

pub(in crate::catalog::english::argument) fn format_failure_detail(
    message: &str,
    presented_values: &[bray_diagnostics::DiagnosticPresentedValue],
) -> String {
    use bray_diagnostics::DiagnosticPresentedValue as Value;

    let mut output = message.to_owned();

    for presented in presented_values {
        let (label, value) = match presented {
            Value::HostReport(report) => ("host report", super::super::source::format_english_foreign_text(report)),
            Value::ActualValue(value) => ("actual value", value.to_string()),
            Value::SupportedLimit(limit) => ("supported limit", limit.to_string()),
            Value::SourceBytes(bytes) => ("source bytes", bytes.to_string()),
            Value::RequestedProduct(product) => ("requested product", product.to_string()),
            Value::LoadedPackage(package) => ("loaded package", package.to_string()),
            Value::LoadedProductKind(kind) => (
                "loaded product kind",
                super::super::emission::format_english_product_kind(*kind).to_owned(),
            ),
            Value::ExpectedVariadic(variadic) => ("expected variadic signature", variadic.to_string()),
            Value::ActualVariadic(variadic) => ("actual variadic signature", variadic.to_string()),
            Value::ExpectedPanicReportContext(context) => ("expected panic report context", context.to_string()),
            Value::ActualPanicReportContext(context) => ("actual panic report context", context.to_string()),
            Value::ExpectedParameters(parameters) => ("expected parameter count", parameters.len().to_string()),
            Value::ActualParameters(parameters) => ("actual parameter count", parameters.len().to_string()),
            Value::RuntimeRole(role) => ("runtime role", format_english_runtime_role(*role).to_owned()),
            Value::FrameOperation(operation) => (
                "task execution operation",
                format_english_frame_operation(*operation).to_owned(),
            ),
            Value::RuntimeCapability(capability) => {
                ("runtime capability", format_english_runtime_capability(*capability).to_owned())
            }
            Value::PlatformRole(role) => ("platform role", format_english_quoted_text(role.bounded())),
            Value::FirstRole(role) => ("first role", format_english_source_role(role)),
            Value::DuplicateRole(role) => ("duplicate role", format_english_source_role(role)),
            Value::InterfaceValidation(failure) => {
                output.push_str(". ");
                output.push_str(&super::super::interface::format_english_interface_validation_failure(failure));

                continue;
            }
            Value::BackendReport(report) => {
                output.push_str(". the native-code generator reported ");
                output.push_str(&super::super::source::format_english_foreign_text(report));

                continue;
            }
            Value::CodegenLimit(limit) => {
                output.push_str(". ");
                output.push_str(&format_english_codegen_limit(*limit));

                continue;
            }
        };

        output.push_str(". ");
        output.push_str(label);
        output.push_str(": ");
        output.push_str(&value);
    }

    output
}

/// Renders the exact limit that stopped native code generation.
pub(in crate::catalog::english::argument) fn format_english_codegen_limit(
    limit: bray_diagnostics::DiagnosticCodegenLimit,
) -> String {
    use bray_diagnostics::DiagnosticArtifactContentProblem as Problem;
    use bray_diagnostics::DiagnosticCodegenLimit as Limit;

    match limit {
        Limit::TargetValue { constraint, actual } => {
            format!(
                "{} {actual} exceeds what the target supports",
                format_english_target_constraint(constraint)
            )
        }
        Limit::Resource { resource, actual } => {
            format!(
                "{} {actual} exceeds the supported range",
                format_english_codegen_resource(resource)
            )
        }
        Limit::ArtifactContent { artifact, problem: Problem::LengthExceeded } => format!(
            "{} content exceeds the supported artifact length",
            format_english_artifact_kind(artifact)
        ),
    }
}

const fn format_english_codegen_resource(resource: bray_diagnostics::DiagnosticCodegenResource) -> &'static str {
    use bray_diagnostics::DiagnosticCodegenResource as Resource;

    match resource {
        Resource::AbiParameterCount => "ABI parameter count",
        Resource::AbiParameterIndex => "ABI parameter index",
        Resource::AbiResultPiece => "ABI result piece index",
        Resource::AggregateElementIndex => "aggregate element index",
        Resource::AggregateFieldIndex => "aggregate field index",
        Resource::ArrayElementIndex => "array element index",
        Resource::ArrayLength => "array length",
        Resource::AssemblyArgumentOrdinal => "inline assembly argument position",
        Resource::AssemblyParameterCount => "inline assembly parameter count",
        Resource::CallbackFieldIndex => "callback field index",
        Resource::ConstantArrayLength => "constant array length",
        Resource::ConstructionFieldOrdinal => "construction field position",
        Resource::ConstructionInputOrdinal => "construction input position",
        Resource::FrameStateCount => "suspension state count",
        Resource::FrameTerminalState => "final suspension state",
        Resource::FrameContextFieldIndex => "suspension context field index",
        Resource::FrameDescriptorFieldIndex => "suspension layout field index",
        Resource::FrameProgressFieldIndex => "suspension progress field index",
        Resource::HostEffectProgressKind => "host effect progress kind",
        Resource::PlaceFieldIndex => "field index",
        Resource::RangeStartIndex => "range start index",
        Resource::StaticArrayIndex => "static array index",
        Resource::StaticArrayLength => "static array length",
        Resource::StaticPaddingSize => "static padding size",
        Resource::TextValueFieldIndex => "text value field index",
        Resource::CallBrIndirectDestinationCount => "inline assembly jump target count",
        Resource::CallBrArgumentCount => "inline assembly argument count",
        Resource::FrameStorageFieldIndex => "suspension storage field index",
        Resource::FieldEndOffset => "field end offset",
        Resource::NamedTypeCount => "named type count",
    }
}

const fn format_english_target_constraint(constraint: bray_diagnostics::DiagnosticTargetConstraint) -> &'static str {
    use bray_diagnostics::DiagnosticTargetConstraint as Constraint;

    match constraint {
        Constraint::AddressSpace => "address space",
        Constraint::AggregateFieldCount => "aggregate field count",
        Constraint::AlignmentCarrierLanes => "alignment carrier width",
        Constraint::AllocationAlignment => "allocation alignment",
        Constraint::ArrayLength => "array length",
        Constraint::CallPanicReportAlignment => "call panic report alignment",
        Constraint::MemoryBufferAlignment => "memory buffer alignment",
        Constraint::MemoryCopyAlignment => "memory copy alignment",
        Constraint::NormalReportAlignment => "normal report alignment",
        Constraint::PaddingSize => "padding size",
        Constraint::PanicReportAlignment => "panic report alignment",
        Constraint::PanicReportMoveAlignment => "panic report move alignment",
    }
}

const fn format_english_semantic_data(data: bray_diagnostics::DiagnosticSemanticData) -> &'static str {
    use bray_diagnostics::DiagnosticSemanticData as Data;

    match data {
        Data::BoundExpression => "resolved expressions",
        Data::BoundUnit => "resolved declaration bodies",
        Data::CallableSignature => "callable signatures",
        Data::ConstantDefinition => "constant definitions",
        Data::ConstantTerm => "constant terms",
        Data::DeclarationRecord => "declaration records",
        Data::ExecutionEvidence => "execution evidence records",
        Data::GenericConstraint => "generic constraints",
        Data::GenericSubstitution => "generic substitutions",
        Data::Implementation => "implementations",
        Data::ImplementationCandidate => "implementation candidates",
        Data::ImplementationUsing => "implementation using clauses",
        Data::ImportedTemplate => "imported templates",
        Data::IterationProtocol => "iteration protocols",
        Data::IterationSource => "iteration sources",
        Data::LiteralValue => "literal values",
        Data::MemberName => "member names",
        Data::OperationSelection => "operation selections",
        Data::RuntimeDefault => "runtime defaults",
        Data::SourceAnchor => "source anchors",
        Data::SourceSnapshot => "source snapshots",
        Data::Symbol => "symbols",
        Data::SymbolKey => "symbol keys",
        Data::SymbolQuery => "symbol lookups",
        Data::Syntax => "syntax nodes",
        Data::ContainingModule => "containing modules",
        Data::TraitApplication => "trait applications",
        Data::Type => "types",
        Data::LifecycleMember => "lifecycle members",
        Data::TypeSurface => "type surfaces",
        Data::Diagnostic => "diagnostics",
    }
}

const fn format_english_runtime_capability(capability: bray_diagnostics::DiagnosticRuntimeCapability) -> &'static str {
    use bray_diagnostics::DiagnosticRuntimeCapability as Capability;

    match capability {
        Capability::PerformanceObservation => "performance observation",
        Capability::CooperativeExecution => "cooperative task execution",
        Capability::LocalLanes => "thread-local task lanes",
        Capability::MigratableLanes => "migratable task lanes",
        Capability::MainThreadLane => "main-thread lane",
        Capability::Reactor => "external event reactor",
    }
}

const fn format_english_runtime_selection_reason(
    reason: bray_diagnostics::DiagnosticRuntimeSelectionReason,
) -> &'static str {
    use bray_diagnostics::DiagnosticRuntimeSelectionReason as Reason;

    match reason {
        Reason::RuntimeIdentityMismatch => "the selected runtime is not the runtime the product requires",
        Reason::RuntimeAbiMismatch => "the selected runtime uses a different runtime interface version",
        Reason::TargetMismatch => "the selected runtime targets another platform",
        Reason::PanicAbiMismatch => "the selected runtime uses a different panic interface",
        Reason::FrameAbiMismatch => "the selected runtime uses a different task execution interface",
        Reason::MissingCapability => "the selected runtime lacks a required capability",
        Reason::MissingRole => "the selected runtime lacks a required role",
    }
}

const fn format_english_frame_operation(operation: bray_diagnostics::DiagnosticFrameOperation) -> &'static str {
    use bray_diagnostics::DiagnosticFrameOperation as Operation;

    match operation {
        Operation::Resume => "task resumption",
        Operation::TaskBroadcast => "cancellation broadcast",
        Operation::LifecycleResolution => "lifecycle resolution",
        Operation::CompletionMove => "completion transfer",
        Operation::Destruction => "task storage destruction",
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticFailureField, DiagnosticFailureValue, DiagnosticPresentedValue};

    #[test]
    fn capacity_rendering_retains_the_count_without_internal_identities() {
        let message = super::format_english_semantic_query_failure(
            &bray_diagnostics::DiagnosticSemanticQueryFailure::new(
                bray_diagnostics::DiagnosticSemanticQueryReason::SymbolCapacityExceeded,
                [DiagnosticFailureField::new(
                    "symbol",
                    DiagnosticFailureValue::Identity([7; 32]),
                )],
            )
            .with_presented_values([DiagnosticPresentedValue::ActualValue(4294967296)]),
        );

        assert!(message.contains("declaration count"));
        assert!(message.contains("4294967296"));
        assert!(!message.contains("symbol_capacity_exceeded"));
        assert!(!message.contains("07070707"));
        assert!(!message.contains("internal compiler error"));
    }
}
