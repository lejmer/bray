use bray_diagnostics::DiagnosticArgValue;
use bray_diagnostics::{
    DiagnosticNativeProductFailureKind as NativeFailureKind, DiagnosticRetainedGenerationProblem as RetainedProblem,
};
use serde::Serialize;

use super::emission::{
    DiagnosticEmissionFieldJson, codegen_limit_fields, diagnostic_failure_context, diagnostic_failure_facts,
    fact_runtime_failure_context, foreign_query_failure_context, native_link_input_failure_context,
    product_query_failure_context, semantic_value_failure_context, text_field,
};
use super::{
    DiagnosticArtifactDigestJson, DiagnosticCallableOverloadProblemJson, DiagnosticEmissionFailureJson,
    DiagnosticExternalToolExitJson, DiagnosticImplementationOverloadProblemJson, DiagnosticInterfaceSymbolIdentityJson,
    DiagnosticLinkRequirementJson, DiagnosticLinkerDriverIdentityJson, DiagnosticOutputSinkJson,
    DiagnosticPatternCoverageJson, DiagnosticProblemJson, DiagnosticProjectCommandFailureJson,
    DiagnosticProjectDependencyCycleMemberJson, DiagnosticProjectSelectionJson, DiagnosticRuntimeAbiVersionJson,
    DiagnosticRuntimeArtifactProblemJson, DiagnosticSelectionCandidatesJson, DiagnosticSelectionRejectionsJson,
    DiagnosticSourceInputJson, DiagnosticStorageAccessJson, DiagnosticTraitFulfillmentMismatchJson, DiagnosticTypeJson,
    DiagnosticUnsupportedEmissionReasonJson, SourceSpanJson, array_generator_problem_json, callback_state_problem_json,
    copy_contract_problem_json, interface_semantic_problem_json, interface_symbol_graph_problem_json,
    interface_validation_failure_json, layout_problem_json, native_link_directive_problem_json,
    native_symbol_directive_problem_json, platform_service_signature_problem_json, propagation_problem_json,
    refinement_capacity_json, target_control_problem_json, target_control_requirement_json, union_tag_problem_json,
};
use crate::output::diagnostic::source_map::DiagnosticSourceMap;
use crate::output::path_to_output_string;

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticArgValueJson {
    ContractObligation(super::contract::ContractObligationJson),
    WitnessTransfer(super::contract::WitnessTransferJson),
    OwnedInputChange(&'static str),
    UncheckableCondition(&'static str),
    AssertedCondition(super::contract::ConditionJson),
    ExecutionProofFailure(super::contract::ExecutionProofFailureJson),
    Count(u64),
    Byte(u8),
    ByteCount(u64),
    ArtifactDigest(DiagnosticArtifactDigestJson),
    ArtifactKind(&'static str),
    ArtifactOrdinal(u32),
    TargetRepresentation(&'static str),
    CallableAbi(&'static str),
    AlignmentKind(&'static str),
    Character(char),
    DeclarationName(String),
    ReferencedName(String),
    CodegenBackendIdentity(String),
    CodegenBackendReport(String),
    CodegenLimit(Vec<DiagnosticEmissionFieldJson>),
    LinkerDriverIdentity(DiagnosticLinkerDriverIdentityJson),
    PackageIdentity(String),
    ProductIdentity(String),
    TargetTriple(String),
    TargetIdentity(String),
    TargetFact(DiagnosticTargetFactJson),
    TargetValue(DiagnosticTargetValueJson),
    NativeProductFailureKind(DiagnosticNativeProductFailureJson),
    EmissionFailure(DiagnosticEmissionFailureJson),
    EmissionArtifactOperation(&'static str),
    StorageOperation(&'static str),
    RetainedGenerationProblem {
        problem: &'static str,
        expected_revision: Option<u32>,
        actual_revision: Option<u32>,
        expected_read_only: Option<bool>,
        actual_read_only: Option<bool>,
        expected_unix_mode: Option<u32>,
        actual_unix_mode: Option<u32>,
    },
    LinkInputKind(&'static str),
    LinkedArtifactKind(&'static str),
    LinkedProductKind(&'static str),
    ProductKind(&'static str),
    DebugInformationMode(&'static str),
    DebugOutputMode(&'static str),
    AssemblySyntax(&'static str),
    ArtifactRequirement(&'static str),
    NameKind(&'static str),
    FilePath(String),
    InputIndex(u64),
    InterfaceLimit(&'static str),
    InterfaceSection(&'static str),
    InterfaceSymbolIdentity(DiagnosticInterfaceSymbolIdentityJson),
    InterfaceSymbolGraphProblem(DiagnosticProblemJson),
    InterfaceSemanticProblem(DiagnosticProblemJson),
    InterfaceValidationFailure(DiagnosticProblemJson),
    ProjectSelectionProblem(DiagnosticProjectSelectionJson),
    ProjectCommandFailure(DiagnosticProjectCommandFailureJson),
    ProjectGeneratorFailure(super::DiagnosticProjectGeneratorFailureJson),
    ProjectManifestField(&'static str),
    ProjectDependencyCycleMember(DiagnosticProjectDependencyCycleMemberJson),
    TargetPredicateValueKind(&'static str),
    UnsupportedEmissionReason(DiagnosticUnsupportedEmissionReasonJson),
    IoErrorKind(&'static str),
    ExternalToolOperation(&'static str),
    ExternalToolFailureKind(&'static str),
    ExternalToolExit(DiagnosticExternalToolExitJson),
    LinkRequirement(DiagnosticLinkRequirementJson),
    LinkOptimizationReportProblem(&'static str),
    DocumentParseKind(&'static str),
    StandardLibraryManifestProblem(DiagnosticProblemJson),
    DependencySubjectKind(&'static str),
    DependencyRequirementKind(&'static str),
    OutputSink(DiagnosticOutputSinkJson),
    Visibility(&'static str),
    ModuleTrust(&'static str),
    SourceCount(u64),
    SourceInputKind(&'static str),
    SourceInput(DiagnosticSourceInputJson),
    SyntaxKind(&'static str),
    TextOffset(u32),
    TokenText(String),
    SourceSpan(SourceSpanJson),
    WorkerCount(u64),
    Revision(u64),
    RuntimeAbi(DiagnosticRuntimeAbiVersionJson),
    RuntimeArtifactProblem(DiagnosticRuntimeArtifactProblemJson),
    Type(DiagnosticTypeJson),
    SelectionKind(&'static str),
    SelectionCandidates(DiagnosticSelectionCandidatesJson),
    SelectionRejections(DiagnosticSelectionRejectionsJson),
    NativeLinkDirectiveProblem(DiagnosticProblemJson),
    NativeSymbolDirectiveProblem(DiagnosticProblemJson),
    PlatformServiceSignatureProblem(DiagnosticProblemJson),
    TraitFulfillmentMismatch(DiagnosticTraitFulfillmentMismatchJson),
    ImplementationOverloadProblem(DiagnosticImplementationOverloadProblemJson),
    CallableOverloadProblem(DiagnosticCallableOverloadProblemJson),
    ExpressionCategory(&'static str),
    ConstantOperation(&'static str),
    LayoutProblem(DiagnosticProblemJson),
    UnionTagProblem(DiagnosticProblemJson),
    CopyContractProblem(DiagnosticProblemJson),
    StoredTypeProblem(DiagnosticProblemJson),
    PropagationProblem(DiagnosticProblemJson),
    ArrayGeneratorCardinalityProblem(DiagnosticProblemJson),
    RefinementCapacity(DiagnosticProblemJson),
    MemoryOperation(&'static str),
    CallbackStateProblem(DiagnosticProblemJson),
    TargetControlProblem(DiagnosticProblemJson),
    TargetControlRequirement(DiagnosticProblemJson),
    StorageAccess(DiagnosticStorageAccessJson),
    PatternCoverage(DiagnosticPatternCoverageJson),
    PatternUnreachability(&'static str),
}

impl DiagnosticArgValueJson {
    pub(in crate::output::diagnostic::json) fn from_value(
        value: &DiagnosticArgValue,
        source_map: &DiagnosticSourceMap<'_>,
    ) -> Self {
        match value {
            DiagnosticArgValue::ContractObligation(value) => {
                Self::ContractObligation(super::contract::ContractObligationJson::from_obligation(value))
            }
            DiagnosticArgValue::WitnessTransfer(value) => {
                Self::WitnessTransfer(super::contract::WitnessTransferJson::from_failure(value))
            }
            DiagnosticArgValue::OwnedInputChange(change) => Self::OwnedInputChange((*change).as_str()),
            DiagnosticArgValue::UncheckableCondition(condition) => Self::UncheckableCondition((*condition).as_str()),
            DiagnosticArgValue::AssertedCondition(condition) => {
                Self::AssertedCondition(super::contract::ConditionJson::from_condition(condition))
            }
            DiagnosticArgValue::ExecutionProofFailure(value) => {
                Self::ExecutionProofFailure(super::contract::ExecutionProofFailureJson::from_failure(*value))
            }
            DiagnosticArgValue::Count(count) => Self::Count(*count),
            DiagnosticArgValue::Byte(byte) => Self::Byte(*byte),
            DiagnosticArgValue::ByteCount(byte_count) => Self::ByteCount(*byte_count),
            DiagnosticArgValue::ArtifactDigest(digest) => {
                Self::ArtifactDigest(DiagnosticArtifactDigestJson::from_digest(digest))
            }
            DiagnosticArgValue::ArtifactKind(kind) => Self::ArtifactKind((*kind).as_str()),
            DiagnosticArgValue::ArtifactOrdinal(ordinal) => Self::ArtifactOrdinal(*ordinal),
            DiagnosticArgValue::TargetRepresentation(kind) => Self::TargetRepresentation((*kind).as_str()),
            DiagnosticArgValue::CallableAbi(abi) => Self::CallableAbi((*abi).as_str()),
            DiagnosticArgValue::AlignmentKind(kind) => Self::AlignmentKind((*kind).as_str()),
            DiagnosticArgValue::Character(character) => Self::Character(*character),
            DiagnosticArgValue::DeclarationName(name) => Self::DeclarationName(name.as_str().to_owned()),
            DiagnosticArgValue::ReferencedName(name) => Self::ReferencedName(name.as_str().to_owned()),
            DiagnosticArgValue::CodegenBackendIdentity(identity) => {
                Self::CodegenBackendIdentity(identity.as_str().to_owned())
            }
            DiagnosticArgValue::CodegenBackendReport(report) => Self::CodegenBackendReport(report.into()),
            DiagnosticArgValue::CodegenLimit(limit) => Self::CodegenLimit(codegen_limit_fields(*limit)),
            DiagnosticArgValue::LinkerDriverIdentity(identity) => Self::LinkerDriverIdentity(identity.into()),
            DiagnosticArgValue::PackageIdentity(identity) => Self::PackageIdentity(identity.as_str().to_owned()),
            DiagnosticArgValue::ProductIdentity(identity) => Self::ProductIdentity(identity.as_str().to_owned()),
            DiagnosticArgValue::TargetTriple(target) => Self::TargetTriple(target.as_str().to_owned()),
            DiagnosticArgValue::TargetIdentity(target) => Self::TargetIdentity(target.as_str().to_owned()),
            DiagnosticArgValue::TargetFact(fact) => Self::TargetFact(fact.into()),
            DiagnosticArgValue::TargetValue(value) => Self::TargetValue(value.into()),
            DiagnosticArgValue::NativeProductFailureKind(kind) => {
                Self::NativeProductFailureKind(DiagnosticNativeProductFailureJson::from_kind(kind))
            }
            DiagnosticArgValue::EmissionFailure(failure) => {
                Self::EmissionFailure(DiagnosticEmissionFailureJson::from_failure(failure))
            }
            DiagnosticArgValue::RetainedGenerationProblem(problem) => retained_generation_problem_json(problem),
            DiagnosticArgValue::StorageOperation(operation) => Self::StorageOperation(operation.as_str()),
            DiagnosticArgValue::EmissionArtifactOperation(kind) => Self::EmissionArtifactOperation((*kind).as_str()),
            DiagnosticArgValue::LinkInputKind(kind) => Self::LinkInputKind((*kind).as_str()),
            DiagnosticArgValue::LinkedArtifactKind(kind) => Self::LinkedArtifactKind((*kind).as_str()),
            DiagnosticArgValue::LinkedProductKind(kind) => Self::LinkedProductKind((*kind).as_str()),
            DiagnosticArgValue::ProductKind(kind) => Self::ProductKind((*kind).as_str()),
            DiagnosticArgValue::DebugInformationMode(kind) => Self::DebugInformationMode((*kind).as_str()),
            DiagnosticArgValue::DebugOutputMode(kind) => Self::DebugOutputMode((*kind).as_str()),
            DiagnosticArgValue::AssemblySyntax(kind) => Self::AssemblySyntax((*kind).as_str()),
            DiagnosticArgValue::ArtifactRequirement(kind) => Self::ArtifactRequirement((*kind).as_str()),
            DiagnosticArgValue::NameKind(kind) => Self::NameKind((*kind).as_str()),
            DiagnosticArgValue::FilePath(path) => Self::FilePath(path_to_output_string(path)),
            DiagnosticArgValue::InputIndex(input_index) => Self::InputIndex(*input_index),
            DiagnosticArgValue::InterfaceLimit(limit) => Self::InterfaceLimit((*limit).as_str()),
            DiagnosticArgValue::InterfaceSection(section) => Self::InterfaceSection((*section).as_str()),
            DiagnosticArgValue::InterfaceSymbolIdentity(identity) => {
                Self::InterfaceSymbolIdentity(DiagnosticInterfaceSymbolIdentityJson::from_identity(identity))
            }
            DiagnosticArgValue::InterfaceSymbolGraphProblem(problem) => {
                Self::InterfaceSymbolGraphProblem(interface_symbol_graph_problem_json(problem))
            }
            DiagnosticArgValue::InterfaceSemanticProblem(problem) => {
                Self::InterfaceSemanticProblem(interface_semantic_problem_json(problem))
            }
            DiagnosticArgValue::InterfaceValidationFailure(failure) => {
                Self::InterfaceValidationFailure(interface_validation_failure_json(failure))
            }
            DiagnosticArgValue::ProjectSelectionProblem(problem) => {
                Self::ProjectSelectionProblem(DiagnosticProjectSelectionJson::from_problem(problem))
            }
            DiagnosticArgValue::ProjectGeneratorFailure(failure) => {
                Self::ProjectGeneratorFailure(super::DiagnosticProjectGeneratorFailureJson::from(failure))
            }
            DiagnosticArgValue::ProjectCommandFailure(failure) => {
                Self::ProjectCommandFailure(DiagnosticProjectCommandFailureJson::from_failure(failure))
            }
            DiagnosticArgValue::ProjectManifestField(field) => Self::ProjectManifestField((*field).as_str()),
            DiagnosticArgValue::ProjectDependencyCycleMember(member) => {
                Self::ProjectDependencyCycleMember(DiagnosticProjectDependencyCycleMemberJson::from_member(member))
            }
            DiagnosticArgValue::TargetPredicateValueKind(kind) => Self::TargetPredicateValueKind((*kind).as_str()),
            DiagnosticArgValue::UnsupportedEmissionReason(reason) => {
                Self::UnsupportedEmissionReason(DiagnosticUnsupportedEmissionReasonJson::from_reason(reason))
            }
            DiagnosticArgValue::IoErrorKind(kind) => Self::IoErrorKind((*kind).as_str()),
            DiagnosticArgValue::ExternalToolOperation(kind) => Self::ExternalToolOperation((*kind).as_str()),
            DiagnosticArgValue::ExternalToolFailureKind(kind) => Self::ExternalToolFailureKind((*kind).as_str()),
            DiagnosticArgValue::ExternalToolExit(exit) => {
                Self::ExternalToolExit(DiagnosticExternalToolExitJson::from_exit(exit))
            }
            DiagnosticArgValue::LinkRequirement(requirement) => {
                Self::LinkRequirement(DiagnosticLinkRequirementJson::from_requirement(requirement))
            }
            DiagnosticArgValue::LinkOptimizationReportProblem(problem) => {
                Self::LinkOptimizationReportProblem((*problem).as_str())
            }
            DiagnosticArgValue::DocumentParseKind(kind) => Self::DocumentParseKind((*kind).as_str()),
            DiagnosticArgValue::StandardLibraryManifestProblem(problem) => {
                Self::StandardLibraryManifestProblem(standard_library_manifest_problem_json(problem))
            }
            DiagnosticArgValue::DependencySubjectKind(kind) => Self::DependencySubjectKind((*kind).as_str()),
            DiagnosticArgValue::DependencyRequirementKind(kind) => Self::DependencyRequirementKind((*kind).as_str()),
            DiagnosticArgValue::OutputSink(sink) => Self::OutputSink(DiagnosticOutputSinkJson::from_sink(sink)),
            DiagnosticArgValue::Visibility(visibility) => Self::Visibility((*visibility).as_str()),
            DiagnosticArgValue::ModuleTrust(trust) => Self::ModuleTrust((*trust).as_str()),
            DiagnosticArgValue::SourceCount(source_count) => Self::SourceCount(*source_count),
            DiagnosticArgValue::SourceInputKind(kind) => Self::SourceInputKind((*kind).as_str()),
            DiagnosticArgValue::SourceInput(input) => Self::SourceInput(DiagnosticSourceInputJson::from_input(input)),
            DiagnosticArgValue::SyntaxKind(kind) => Self::SyntaxKind((*kind).as_str()),
            DiagnosticArgValue::TextOffset(offset) => Self::TextOffset(offset.bytes()),
            DiagnosticArgValue::TokenText(text) => Self::TokenText(text.structured_output_source().to_owned()),
            DiagnosticArgValue::SourceSpan(span) => Self::SourceSpan(SourceSpanJson::from_span(*span, source_map)),
            DiagnosticArgValue::WorkerCount(worker_count) => Self::WorkerCount(*worker_count),
            DiagnosticArgValue::Revision(revision) => Self::Revision(*revision),
            DiagnosticArgValue::RuntimeAbi(version) => {
                Self::RuntimeAbi(DiagnosticRuntimeAbiVersionJson::from_version(version))
            }
            DiagnosticArgValue::RuntimeArtifactProblem(problem) => {
                Self::RuntimeArtifactProblem(DiagnosticRuntimeArtifactProblemJson::from_problem(problem))
            }
            DiagnosticArgValue::Type(ty) => Self::Type(DiagnosticTypeJson::from_type(ty)),
            DiagnosticArgValue::SelectionKind(kind) => Self::SelectionKind((*kind).as_str()),
            DiagnosticArgValue::SelectionCandidates(candidates) => {
                Self::SelectionCandidates(DiagnosticSelectionCandidatesJson::from_candidates(candidates))
            }
            DiagnosticArgValue::SelectionRejections(rejections) => {
                Self::SelectionRejections(DiagnosticSelectionRejectionsJson::from_rejections(rejections))
            }
            DiagnosticArgValue::NativeLinkDirectiveProblem(problem) => {
                Self::NativeLinkDirectiveProblem(native_link_directive_problem_json(problem))
            }
            DiagnosticArgValue::NativeSymbolDirectiveProblem(problem) => {
                Self::NativeSymbolDirectiveProblem(native_symbol_directive_problem_json(problem))
            }
            DiagnosticArgValue::PlatformServiceSignatureProblem(problem) => {
                Self::PlatformServiceSignatureProblem(platform_service_signature_problem_json(problem))
            }
            DiagnosticArgValue::TraitFulfillmentMismatch(mismatch) => {
                Self::TraitFulfillmentMismatch(DiagnosticTraitFulfillmentMismatchJson::from_mismatch(mismatch))
            }
            DiagnosticArgValue::ImplementationOverloadProblem(problem) => {
                Self::ImplementationOverloadProblem(DiagnosticImplementationOverloadProblemJson::from_problem(problem))
            }
            DiagnosticArgValue::CallableOverloadProblem(problem) => {
                Self::CallableOverloadProblem(DiagnosticCallableOverloadProblemJson::from_problem(problem))
            }
            DiagnosticArgValue::ExpressionCategory(kind) => Self::ExpressionCategory((*kind).as_str()),
            DiagnosticArgValue::ConstantOperation(operation) => Self::ConstantOperation((*operation).as_str()),
            DiagnosticArgValue::LayoutProblem(problem) => Self::LayoutProblem(layout_problem_json(problem)),
            DiagnosticArgValue::UnionTagProblem(problem) => Self::UnionTagProblem(union_tag_problem_json(problem)),
            DiagnosticArgValue::CopyContractProblem(problem) => {
                Self::CopyContractProblem(copy_contract_problem_json(*problem))
            }
            DiagnosticArgValue::StoredTypeProblem(problem) => {
                Self::StoredTypeProblem(DiagnosticProblemJson::without_context(problem.category()))
            }
            DiagnosticArgValue::PropagationProblem(problem) => {
                Self::PropagationProblem(propagation_problem_json(problem))
            }
            DiagnosticArgValue::ArrayGeneratorCardinalityProblem(problem) => {
                Self::ArrayGeneratorCardinalityProblem(array_generator_problem_json(problem))
            }
            DiagnosticArgValue::RefinementCapacity(capacity) => {
                Self::RefinementCapacity(refinement_capacity_json(*capacity))
            }
            DiagnosticArgValue::MemoryOperation(operation) => Self::MemoryOperation(operation.as_str()),
            DiagnosticArgValue::CallbackStateProblem(problem) => {
                Self::CallbackStateProblem(callback_state_problem_json(*problem))
            }
            DiagnosticArgValue::TargetControlProblem(problem) => {
                Self::TargetControlProblem(target_control_problem_json(problem))
            }
            DiagnosticArgValue::TargetControlRequirement(requirement) => {
                Self::TargetControlRequirement(target_control_requirement_json(requirement))
            }
            DiagnosticArgValue::StorageAccess(access) => {
                Self::StorageAccess(DiagnosticStorageAccessJson::from_access(access))
            }
            DiagnosticArgValue::PatternCoverage(coverage) => {
                Self::PatternCoverage(DiagnosticPatternCoverageJson::from_coverage(coverage))
            }
            DiagnosticArgValue::PatternUnreachability(reason) => Self::PatternUnreachability(reason.as_str()),
        }
    }
}

fn native_product_detail_context<Reason: Copy>(
    detail: &bray_diagnostics::DiagnosticNativeProductFailureDetail<Reason>,
) -> Vec<super::emission::DiagnosticEmissionFieldJson> {
    let mut context = diagnostic_failure_context(detail.context());

    context.extend(diagnostic_failure_facts(detail.facts()));

    context
}

fn retained_generation_problem_json(
    problem: &bray_diagnostics::DiagnosticRetainedGenerationProblem,
) -> DiagnosticArgValueJson {
    let (expected_read_only, actual_read_only) = match problem {
        RetainedProblem::ReadOnly { expected, actual } => (Some(*expected), Some(*actual)),
        _ => (None, None),
    };

    let (expected_unix_mode, actual_unix_mode) = match problem {
        RetainedProblem::UnixMode { expected, actual } => (*expected, *actual),
        _ => (None, None),
    };

    DiagnosticArgValueJson::RetainedGenerationProblem {
        problem: problem.as_str(),
        expected_revision: problem.revisions().map(|(expected, _)| expected),
        actual_revision: problem.revisions().map(|(_, actual)| actual),
        expected_read_only,
        actual_read_only,
        expected_unix_mode,
        actual_unix_mode,
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticNativeProductFailureJson {
    reason: &'static str,
    context: Vec<DiagnosticEmissionFieldJson>,
}

impl DiagnosticNativeProductFailureJson {
    fn from_kind(kind: &bray_diagnostics::DiagnosticNativeProductFailureKind) -> Self {
        let context = match kind {
            NativeFailureKind::EvaluationCycle(failure) => diagnostic_failure_context(failure.context()),
            NativeFailureKind::EvaluationRuntime(failure) => fact_runtime_failure_context(failure),
            NativeFailureKind::EvaluationSemanticQuery(failure) => {
                let mut context = vec![text_field("category", failure.reason().category())];

                context.extend(diagnostic_failure_context(failure.context()));
                context.extend(diagnostic_failure_facts(failure.facts()));

                context
            }
            NativeFailureKind::EvaluationSemanticValue(failure) => semantic_value_failure_context(*failure),
            NativeFailureKind::EvaluationBinding(failure) => match failure.semantic_value_failure() {
                Some(failure) => semantic_value_failure_context(failure),
                None => diagnostic_failure_context(failure.context()),
            },
            NativeFailureKind::EvaluationProduct(failure) => product_query_failure_context(failure),
            NativeFailureKind::EvaluationForeign(failure) => foreign_query_failure_context(failure),
            NativeFailureKind::InvalidNativeLinkInput(failure) => native_link_input_failure_context(failure),
            NativeFailureKind::NativeResolution(detail) => native_product_detail_context(detail),
            NativeFailureKind::CodegenInvalidAbiMapping(Some(detail)) => native_product_detail_context(detail),
            NativeFailureKind::RuntimeSelectionIncompatible(detail) => native_product_detail_context(detail),
            NativeFailureKind::RuntimeSelectionMissingRoleOwner(detail)
            | NativeFailureKind::RuntimeSelectionMissingCapabilityOwner(detail)
            | NativeFailureKind::CodegenBackendUnsupportedArtifact(detail)
            | NativeFailureKind::CodegenBackendUnbuiltTarget(detail)
            | NativeFailureKind::CodegenBackendTargetLimit(detail)
            | NativeFailureKind::CodegenBackendInvalidConfigurationDetail(detail)
            | NativeFailureKind::CodegenBackendLibraryFailure(detail)
            | NativeFailureKind::CodegenBackendToolFailure(detail)
            | NativeFailureKind::CodegenBackendArtifactRead(detail)
            | NativeFailureKind::CodegenBackendArtifactConstruction(detail)
            | NativeFailureKind::CodegenBackendResourceLimit(detail)
            | NativeFailureKind::CodegenBackendArtifactContentLimit(detail)
            | NativeFailureKind::CodegenUnsupportedType(detail)
            | NativeFailureKind::CodegenLayoutOverflow(detail) => native_product_detail_context(detail),
            NativeFailureKind::CodegenExactIntegerCapacity { minimum_bits, maximum_bits } => {
                diagnostic_failure_context(&[
                    bray_diagnostics::DiagnosticFailureField::new(
                        "minimum_bits",
                        bray_diagnostics::DiagnosticFailureValue::Count(*minimum_bits),
                    ),
                    bray_diagnostics::DiagnosticFailureField::new(
                        "maximum_bits",
                        bray_diagnostics::DiagnosticFailureValue::Count(u64::from(*maximum_bits)),
                    ),
                ])
            }
            NativeFailureKind::CodegenBackendNotSelected
            | NativeFailureKind::MissingRuntime
            | NativeFailureKind::MissingStandardLibrary
            | NativeFailureKind::EvaluationCancelled
            | NativeFailureKind::EvaluationSemanticValueStoreCreate
            | NativeFailureKind::CodegenTargetUnsupportedProfile
            | NativeFailureKind::CodegenBackendUnsupportedTarget
            | NativeFailureKind::CodegenBackendTargetMachineUnavailable
            | NativeFailureKind::CodegenBackendInvalidConfiguration
            | NativeFailureKind::CodegenBackendUnavailable
            | NativeFailureKind::CodegenMirCapacityExceeded
            | NativeFailureKind::CodegenInvalidAbiMapping(None) => Vec::new(),
        };

        Self { reason: kind.as_str(), context }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticTargetFactJson {
    Property {
        path: String,
    },
    Layout {
        r#type: DiagnosticTypeJson,
        measure: &'static str,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticTargetValueJson {
    String(String),
    Integer(u64),
    Boolean(bool),
}

impl From<&bray_diagnostics::DiagnosticTargetFact> for DiagnosticTargetFactJson {
    fn from(fact: &bray_diagnostics::DiagnosticTargetFact) -> Self {
        match fact {
            bray_diagnostics::DiagnosticTargetFact::Property(path) => Self::Property { path: path.as_str().to_owned() },
            bray_diagnostics::DiagnosticTargetFact::Layout { ty, measure } => Self::Layout {
                r#type: DiagnosticTypeJson::from_type(ty),
                measure: measure.as_str(),
            },
        }
    }
}

impl From<&bray_diagnostics::DiagnosticTargetValue> for DiagnosticTargetValueJson {
    fn from(value: &bray_diagnostics::DiagnosticTargetValue) -> Self {
        match value {
            bray_diagnostics::DiagnosticTargetValue::String(value) => {
                Self::String(value.structured_output_source().to_owned())
            }
            bray_diagnostics::DiagnosticTargetValue::Integer(value) => Self::Integer(*value),
            bray_diagnostics::DiagnosticTargetValue::Boolean(value) => Self::Boolean(*value),
        }
    }
}

fn standard_library_manifest_problem_json(
    problem: &bray_diagnostics::DiagnosticStandardLibraryManifestProblem,
) -> DiagnosticProblemJson {
    use super::interface::{problem as problem_json, problem_text};
    use bray_diagnostics::DiagnosticStandardLibraryManifestProblem as Problem;

    let context = match problem {
        Problem::InvalidNativeArtifact(cause) => return native_artifact_cause_json(*cause),
        Problem::Malformed(kind) => vec![problem_text("parse_problem", kind.as_str())],
        Problem::UnknownArtifactKind(kind) => vec![problem_text(
            "artifact_kind",
            kind.structured_output_source(),
        )],
        Problem::NonCanonicalEncoding
        | Problem::InvalidDigest
        | Problem::InvalidInterfaceArtifact
        | Problem::InvalidImplementationArtifact
        | Problem::InvalidTargetArtifact
        | Problem::InvalidArtifactPath
        | Problem::MissingArtifact
        | Problem::DuplicateArtifact
        | Problem::DuplicateArtifactPath
        | Problem::MissingTarget
        | Problem::DuplicateTarget
        | Problem::InvalidIdentity
        | Problem::InvalidNativeLink
        | Problem::InvalidPlatformServices
        | Problem::DuplicatePlatformService
        | Problem::NativeDemandUnresolved
        | Problem::NativeProviderConflict
        | Problem::BundleDigestMismatch
        | Problem::LengthExceeded => Vec::new(),
    };

    problem_json(problem.as_str(), context)
}

pub(in crate::output::diagnostic::json) fn native_artifact_cause_json(
    cause: bray_diagnostics::DiagnosticNativeArtifactCause,
) -> DiagnosticProblemJson {
    use super::interface::{problem as problem_json, problem_text};
    use bray_diagnostics::DiagnosticNativeArtifactCause as Cause;

    let context = match cause {
        Cause::IndexMalformed(kind) => vec![problem_text("parse_problem", kind.as_str())],
        Cause::IndexSizeLimitExceeded
        | Cause::IndexUnsupportedSchema
        | Cause::IndexInvalidTarget
        | Cause::IndexInvalidDigest
        | Cause::IndexInvalidSymbol
        | Cause::IndexInvalidLink
        | Cause::IndexDigestMismatch
        | Cause::PayloadDigestMismatch
        | Cause::WrongTarget
        | Cause::WrongProducer
        | Cause::ReadFailure
        | Cause::DuplicateUnit
        | Cause::InvalidSummary
        | Cause::DuplicateDefinition
        | Cause::InvalidAssociation
        | Cause::NoncanonicalSummary
        | Cause::MissingCoRetentionMember
        | Cause::DuplicateCoRetentionGroup
        | Cause::InvalidCoRetentionGroup
        | Cause::UnsupportedTarget
        | Cause::MissingIndex
        | Cause::MissingUnit
        | Cause::UnindexedUnit
        | Cause::InvalidBinding => Vec::new(),
    };

    problem_json(cause.as_str(), context)
}
