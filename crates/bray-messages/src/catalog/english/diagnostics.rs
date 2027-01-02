// rust-style: allow(module-too-large, reason = "the English diagnostic catalog is intentionally one exhaustive flat message mapping")

use bray_diagnostics::{DiagnosticArgName, DiagnosticKind, DiagnosticNoteKind, SeverityKind};

use crate::catalog::{MessageTemplate, MessageTemplatePart};
use crate::rendered_diagnostic::RenderedDiagnosticNoteKind;

use super::interface::diagnostic_template as interface_diagnostic_template;

const SOURCE_FILE_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read "),
    MessageTemplatePart::Arg(DiagnosticArgName::SourceInput),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const SOURCE_INVALID_UTF8: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::SourceInput),
    MessageTemplatePart::Text(" contains invalid UTF-8 starting at byte offset "),
    MessageTemplatePart::Arg(DiagnosticArgName::TextOffset),
];

const CODEGEN_UNSUPPORTED_TARGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" does not support target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
];
const CODEGEN_UNBUILT_TARGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" was built without support for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" and reported "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendReport),
];
const CODEGEN_TARGET_MACHINE_UNAVAILABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" could not create a target machine for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
];
const CODEGEN_UNSUPPORTED_ARTIFACT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" cannot produce "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" output for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
];
const CODEGEN_INVALID_CONFIGURATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" has an incompatible configuration for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
];
const CODEGEN_LIMIT_EXCEEDED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" cannot compile for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenLimit),
];
const CODEGEN_BACKEND_LIBRARY_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generation failed for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(": native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" reported "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendReport),
];
const CODEGEN_BACKEND_TOOL_EXITED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" could not finish target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" because support program "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" exited unsuccessfully: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExternalToolExit),
];
const CODEGEN_ARTIFACT_CONSTRUCTION_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native-code generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendIdentity),
    MessageTemplatePart::Text(" could not construct "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" output for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" and reported "),
    MessageTemplatePart::Arg(DiagnosticArgName::CodegenBackendReport),
];
const NATIVE_PRODUCT_PREPARATION_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot prepare native product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::NativeProductFailureKind),
];
const EMISSION_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot emit product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::EmissionFailure),
];
const EMISSION_TARGET_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot emit product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" because it requests target "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualTargetTriple),
    MessageTemplatePart::Text(" but the compilation selected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedTargetTriple),
];
const CHECKING_CAPACITY_EXCEEDED: &[MessageTemplatePart] =
    &[MessageTemplatePart::Arg(DiagnosticArgName::EmissionFailure)];
const EMISSION_PRODUCT_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot emit requested product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" because this compilation loaded package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedPackageIdentity),
];
const LINKER_UNSUPPORTED_TARGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support target "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_PRODUCT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support product category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_INPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support input category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_INPUT_MODE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support input treatment "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_OUTPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support output category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_SEARCH_PATH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support search-path category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_LINK_MODEL: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support linkage model "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_DEAD_STRIP: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support dead-code removal policy "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_SECTION_GARBAGE_COLLECTION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support section-removal policy "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_DEBUG: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support debug-information policy "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_SUBSYSTEM: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support subsystem "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_SYMBOL: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support symbol requirement "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_STARTUP: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support startup ownership "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_UNSUPPORTED_RUNTIME: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support runtime ownership "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];

const LINKER_UNSUPPORTED_OPTIMIZATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("selected linker does not support optimization requirement "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
];
const LINKER_DRIVER_UNAVAILABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "no configured native linker can satisfy this target and product",
)];
const LINKER_DRIVER_INCOMPATIBLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the selected native linker is incompatible with the validated link plan",
)];
const LINKER_INPUT_MISSING: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native link input "),
    MessageTemplatePart::Arg(DiagnosticArgName::InputIndex),
    MessageTemplatePart::Text(" of category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
    MessageTemplatePart::Text(" is unavailable"),
];
const LINKER_RESPONSE_FILE_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExternalToolOperation),
    MessageTemplatePart::Text(" "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];
const LINKER_INPUT_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read native link input "),
    MessageTemplatePart::Arg(DiagnosticArgName::InputIndex),
    MessageTemplatePart::Text(" of category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];
const LINKER_OUTPUT_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read native linker output "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" of category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
    MessageTemplatePart::Text(" at "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];
const LINKER_STALE_OUTPUT_REMOVAL_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not remove the stale archive output at "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];
const LINKER_INVOCATION_FAILED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the native linker process did not complete successfully",
)];
const LINKER_EXTERNAL_TOOL_IO_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExternalToolOperation),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];
const LINKER_EXTERNAL_TOOL_CONTRACT_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExternalToolOperation),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExternalToolFailureKind),
];
const LINKER_EXTERNAL_TOOL_EXITED_UNSUCCESSFULLY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the native linker completed unsuccessfully: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExternalToolExit),
];
const LINKER_OUTPUT_MISSING: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native linker output "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" of category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
    MessageTemplatePart::Text(" was not produced at "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];
const LINKER_OUTPUT_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native linker output "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" of category "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkRequirement),
    MessageTemplatePart::Text(" at "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" does not satisfy its staging contract"),
];
const LINKER_ARGUMENT_NOT_UNICODE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native link argument "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" is not valid Unicode, which the selected compiler driver requires"),
];
const LINKER_RESOURCE_EXHAUSTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the native linker could not acquire an external-process slot",
)];
const LINKER_OPTIMIZATION_REPORT_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the native linker optimization report for product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" is invalid because "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkOptimizationReportProblem),
];

const SOURCE_TOO_MANY_INPUTS: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot load "),
    MessageTemplatePart::Arg(DiagnosticArgName::SourceInput),
    MessageTemplatePart::Text(": source input count "),
    MessageTemplatePart::Arg(DiagnosticArgName::SourceCount),
    MessageTemplatePart::Text(" exceeds the compact source identity range"),
];

const SOURCE_TEXT_TOO_LARGE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::SourceInput),
    MessageTemplatePart::Text(" is too large: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ByteCount),
    MessageTemplatePart::Text(" bytes"),
];

const INSPECTION_REPORT_WRITE_FAILED: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::ProjectCommandFailure,
)];

const COMPILER_PROFILE_WRITE_FAILED: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::ProjectCommandFailure,
)];

const RUNTIME_ARTIFACT_METADATA_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read runtime artifact metadata "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactPath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const RUNTIME_ARTIFACT_METADATA_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("runtime artifact metadata is invalid: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactPath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::RuntimeArtifactProblem),
];

const RUNTIME_ARTIFACT_TARGET_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("runtime artifact metadata "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactPath),
    MessageTemplatePart::Text(" targets "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualTargetIdentity),
    MessageTemplatePart::Text(" but the compilation selected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedTargetIdentity),
];

const RUNTIME_ARTIFACT_ABI_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("runtime artifact metadata "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactPath),
    MessageTemplatePart::Text(" provides runtime ABI "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualRuntimeAbi),
    MessageTemplatePart::Text(" but the compilation requires "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedRuntimeAbi),
];

const PROJECT_MANIFEST_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read Bray project manifest "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const PROJECT_MANIFEST_PARSE_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not decode Bray project manifest "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" at line "),
    MessageTemplatePart::Arg(DiagnosticArgName::DocumentLine),
    MessageTemplatePart::Text(", column "),
    MessageTemplatePart::Arg(DiagnosticArgName::DocumentColumn),
    MessageTemplatePart::Text(": found "),
    MessageTemplatePart::Arg(DiagnosticArgName::DocumentParseKind),
];

const PROJECT_MANIFEST_UNSUPPORTED_FORMAT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" uses format revision "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualRevision),
    MessageTemplatePart::Text(", but Bray accepts revision "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedRevision),
];

const PROJECT_MANIFEST_INVALID_PATH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" contains non-portable project path "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectPath),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_MANIFEST_INVALID_NAME: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" contains invalid project name "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

macro_rules! project_manifest_selection_message {
    ($name:ident, $text:literal) => {
        const $name: &[MessageTemplatePart] = &[
            MessageTemplatePart::Text($text),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" selected by "),
            MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
            MessageTemplatePart::Text(" in "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
        ];
    };
}

const PROJECT_MANIFEST_MISSING_SELECTION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" has no selection in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_MANIFEST_MISSING_ROOT_PACKAGE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" has no root package in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];
project_manifest_selection_message!(PROJECT_MANIFEST_UNDECLARED_FEATURE, "undeclared package feature ");
project_manifest_selection_message!(PROJECT_MANIFEST_UNKNOWN_SOURCE_ROOT, "unknown package source root ");
const PROJECT_MANIFEST_UNNEEDED_TRUST: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" accepts trusted code from package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
    MessageTemplatePart::Text(", but this package has no trusted module"),
];
const PROJECT_MANIFEST_UNKNOWN_TARGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" selected by "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" is not declared in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];
const PROJECT_MANIFEST_UNKNOWN_CPU: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::UnavailableCpu),
];
const PROJECT_MANIFEST_UNKNOWN_TARGET_PREDICATE_PROPERTY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target predicate property "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" is not defined for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_MANIFEST_TARGET_PREDICATE_VALUE_KIND_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target predicate property "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" of "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" accepts "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedTargetPredicateValueKind),
    MessageTemplatePart::Text(" values, but received a "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualTargetPredicateValueKind),
    MessageTemplatePart::Text(" value"),
];
const PROJECT_MANIFEST_UNEXPECTED_TESTED_LIBRARY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("non-test product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" has a tested library in "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" of "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_PACKAGE_VERSION_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" contains invalid Bray package version "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_PACKAGE_VERSION_MISSING_WORKSPACE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" inherits a package version absent from "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_MANIFEST_DUPLICATE_SELECTION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" repeats selection "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_SOURCE_ROOT_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read project-owned source root "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectPath),
    MessageTemplatePart::Text(" from "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const PROJECT_WORKSPACE_PACKAGE_PATH_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read workspace package path "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectPath),
    MessageTemplatePart::Text(" from "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const PROJECT_SOURCE_ROOT_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read project-owned source root "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectPath),
    MessageTemplatePart::Text(" from "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_SOURCE_ROOT_CONTAINS_SYMLINK: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("project-owned source tree contains symbolic link "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectPath),
    MessageTemplatePart::Text(" under "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_SOURCE_ROOT_CONTAINS_NON_UTF8_PATH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("project-owned source tree contains non-UTF-8 path "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectPath),
    MessageTemplatePart::Text(" under "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_DEPENDENCY_PACKAGE_UNKNOWN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("dependency package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
    MessageTemplatePart::Text(" selected by "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" is absent from the workspace inventory in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_DEPENDENCY_PRODUCT_UNKNOWN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("dependency product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
    MessageTemplatePart::Text("/"),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" selected by "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" is absent from its package in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_DEPENDENCY_PRODUCT_NOT_LIBRARY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("dependency product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
    MessageTemplatePart::Text("/"),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" selected by "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" is not a library in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_DEPENDENCY_PRODUCT_TARGET_UNAVAILABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("dependency product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
    MessageTemplatePart::Text("/"),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" does not support target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" selected by "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_DEPENDENCY_CYCLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("dependency cycle includes "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectDependencyCycleMember),
    MessageTemplatePart::Text(" from "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_COMMAND_SELECTION_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("project command selection rejected: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectSelectionProblem),
];

const PROJECT_GENERATOR_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("source generator "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" failed: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectGeneratorFailure),
];

const PROJECT_COMMAND_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("project command failed: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectCommandFailure),
];

const PROJECT_INITIALIZATION_IDENTITY_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot use "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" as a Bray package identity"),
];

const PROJECT_INITIALIZATION_PATH_CONFLICT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot initialize a Bray project because this path already exists: "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const PROJECT_INITIALIZATION_WRITE_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not initialize a Bray project at "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const FORMATTER_SOURCE_NOT_FORMATTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("source needs formatting: "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const FORMATTER_SOURCE_INVALID_UTF8: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("formatter source contains invalid UTF-8: "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const FORMATTER_SOURCE_TOO_LARGE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("formatter source is too large: "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" ("),
    MessageTemplatePart::Arg(DiagnosticArgName::ByteCount),
    MessageTemplatePart::Text(" bytes)"),
];

const FORMATTER_SOURCE_HAS_SYNTAX_ERRORS: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("formatter source has syntax errors and was not formatted: "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const FORMATTER_SOURCE_WRITE_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not write formatted source "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const FORMATTER_CONFIGURATION_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read formatter configuration "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const FORMATTER_CONFIGURATION_MALFORMED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not decode formatter configuration "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" at line "),
    MessageTemplatePart::Arg(DiagnosticArgName::DocumentLine),
    MessageTemplatePart::Text(", column "),
    MessageTemplatePart::Arg(DiagnosticArgName::DocumentColumn),
    MessageTemplatePart::Text(": found "),
    MessageTemplatePart::Arg(DiagnosticArgName::DocumentParseKind),
];

const FORMATTER_CONFIGURATION_UNKNOWN_RULE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("unknown formatter rule "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const FORMATTER_CONFIGURATION_INVALID_MAXIMUM_WIDTH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("formatter maximum line width must be between 1 and 65535 in "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(". Found "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
];

const REQUEST_MISSING_SOURCE_INPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("at least one source input is required, but the request contains "),
    MessageTemplatePart::Arg(DiagnosticArgName::SourceCount),
];

const REQUEST_INVALID_SOURCE_INPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::SourceInput),
    MessageTemplatePart::Text(" does not provide a stable source identity"),
];

const REQUEST_RESERVED_PACKAGE_IDENTITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("package identity "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" is reserved for toolchain-owned standard library source"),
];

const PROJECT_PACKAGE_IDENTITY_RESERVED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("package identity "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" of "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" is reserved for toolchain-owned standard library source"),
];

const PROJECT_STANDARD_LIBRARY_PACKAGE_IDENTITY_REQUIRED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("standard library workspace package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" of "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" is outside the reserved standard library namespace"),
];

const PROJECT_STANDARD_LIBRARY_ROOT_PACKAGE_REQUIRED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the standard library workspace has no package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedPackageIdentity),
    MessageTemplatePart::Text(" in "),
    MessageTemplatePart::Arg(DiagnosticArgName::ProjectManifestField),
    MessageTemplatePart::Text(" of "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
];

const REQUEST_STANDARD_LIBRARY_PACKAGE_IDENTITY_REQUIRED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("standard library source authority cannot compile package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const PACKAGE_ARTIFACT_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read package artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const PACKAGE_ARTIFACT_WRITE_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not write "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const STANDARD_LIBRARY_MANIFEST_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("standard library manifest "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" contains "),
    MessageTemplatePart::Arg(DiagnosticArgName::StandardLibraryManifestProblem),
];

const TOOLCHAIN_SIGNATURE_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read the signature "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const TOOLCHAIN_SIGNATURE_MISSING: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" has no signature, so it does not belong to this version of Bray"),
];

const TOOLCHAIN_SIGNATURE_WRONG: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the signature of "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" is wrong, so the file does not belong to this version of Bray"),
];

const UNOFFICIAL_STANDARD_LIBRARY_NOT_ACCEPTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this compiler accepts only the official standard library, and another package takes its name",
)];

const UNOFFICIAL_TOOLCHAIN_ACCEPTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this command accepts an unofficial standard library and runtime",
)];

const STANDARD_LIBRARY_ARTIFACT_LENGTH_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("standard library artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" has "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualByteCount),
    MessageTemplatePart::Text(" bytes but expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedByteCount),
];

const STANDARD_LIBRARY_ARTIFACT_DIGEST_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("standard library artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
    MessageTemplatePart::Text(" has digest "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualArtifactDigest),
    MessageTemplatePart::Text(" does not match expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedArtifactDigest),
];

const STANDARD_LIBRARY_TARGET_UNAVAILABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("standard library does not support target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
];

const STANDARD_LIBRARY_RUNTIME_ABI_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" requires runtime ABI "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedRuntimeAbi),
    MessageTemplatePart::Text(" but the standard library provides "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualRuntimeAbi),
];

const REQUEST_DUPLICATE_SOURCE_INPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::SourceInput),
    MessageTemplatePart::Text(" selects a source that is already present"),
];

const REQUEST_INVALID_WORKER_BUDGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("worker budget must be greater than zero, but the request contains "),
    MessageTemplatePart::Arg(DiagnosticArgName::WorkerCount),
];

const REQUEST_UNSUPPORTED_PRODUCT_EMISSION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot emit a native product for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" because "),
    MessageTemplatePart::Arg(DiagnosticArgName::UnsupportedEmissionReason),
];

const SYNTAX_NESTING_LIMIT_EXCEEDED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("syntax nesting exceeds the maximum depth of "),
    MessageTemplatePart::Arg(DiagnosticArgName::MaximumCount),
];

const CHECKING_NO_APPLICABLE_CANDIDATE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("no applicable "),
    MessageTemplatePart::Arg(DiagnosticArgName::SelectionKind),
    MessageTemplatePart::Text(" candidate"),
];

const CHECKING_MUTABLE_INDEX_CONTRACT_REQUIRED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("mutable indexing requires an implementation of "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_UNKNOWN_UNION_VARIANT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("expected union type has no variant named "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_AMBIGUOUS_CANDIDATE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::SelectionKind),
    MessageTemplatePart::Text(" selection is ambiguous between "),
    MessageTemplatePart::Arg(DiagnosticArgName::SelectionCandidates),
];

const CHECKING_UNNAMED_ARGUMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the argument for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" needs its name"),
];

const CHECKING_MISSING_INPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("no value is given for "),
    MessageTemplatePart::Arg(DiagnosticArgName::InputNames),
];

const CHECKING_UNKNOWN_INPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("there is no parameter or field with the name "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" here"),
];

const CHECKING_INCOMPATIBLE_CANDIDATE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the supplied expressions don't fit this "),
    MessageTemplatePart::Arg(DiagnosticArgName::SelectionKind),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::SelectionRejections),
];

const CHECKING_TARGET_REPRESENTATION_UNAVAILABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" does not provide the required "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetRepresentation),
    MessageTemplatePart::Text(" representation"),
];

const CHECKING_TARGET_CALLABLE_ABI_UNAVAILABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" does not provide the required "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableAbi),
    MessageTemplatePart::Text(" callable ABI"),
];

const CHECKING_TARGET_ALIGNMENT_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("required "),
    MessageTemplatePart::Arg(DiagnosticArgName::AlignmentKind),
    MessageTemplatePart::Text(" alignment "),
    MessageTemplatePart::Arg(DiagnosticArgName::RequiredAlignment),
    MessageTemplatePart::Text(" exceeds target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" maximum of "),
    MessageTemplatePart::Arg(DiagnosticArgName::MaximumAlignment),
];

const CHECKING_TARGET_ABI_REPRESENTATION_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableAbi),
    MessageTemplatePart::Text(" callable ABI does not accept "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetRepresentation),
    MessageTemplatePart::Text(" values by value"),
];

const CHECKING_TARGET_MEMORY_OPERATION_UNAVAILABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" does not provide the required "),
    MessageTemplatePart::Arg(DiagnosticArgName::MemoryOperation),
];
const CHECKING_THREAD_LOCAL_STATIC_UNAVAILABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("thread-local static storage is unavailable for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
];
const CHECKING_STATIC_DEPENDENCY_OUTLIVES_OWNER: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a static that all threads share can't depend on a thread-local static",
)];
const CHECKING_STATIC_LIFECYCLE_CYCLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "static initialization and cleanup dependencies must form an ordered graph",
)];
const CHECKING_STATIC_SPECIALIZATION_DIVERGENCE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "generic static recursion must converge on an already selected specialization",
)];
const CHECKING_STATIC_CONSTRAINT_UNSATISFIED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "static generic arguments must satisfy every declared constraint",
)];

const CHECKING_INVALID_TARGET_CONTROL_CONTRACT: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::TargetControlProblem,
)];

const CHECKING_TARGET_CONTROL_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" does not provide "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetControlRequirement),
];

const CHECKING_INVALID_ATOMIC_MEMORY_ORDER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("compile-time memory ordering is invalid for "),
    MessageTemplatePart::Arg(DiagnosticArgName::MemoryOperation),
];

const CHECKING_INVALID_CALLBACK_STATE_CONTEXT: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::CallbackStateProblem,
)];

const BINDING_INVALID_CALLABLE_ABI: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("callable ABI directive "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" does not match a supported ABI form"),
];

const BINDING_DUPLICATE_CALLABLE_ABI: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("callable ABI directive "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" repeats an earlier ABI selection"),
];

const BINDING_CYCLIC_MODULE_EXPORT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("module export path through "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" forms a cycle"),
];

const BINDING_CYCLIC_TYPE_DEFINITION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("type definition of "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" depends on itself"),
];

const BINDING_INTERFACE_TARGET_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(" was checked for a target where "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetDependency),
    MessageTemplatePart::Text(" is "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedTargetValue),
    MessageTemplatePart::Text(", but it is "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualTargetValue),
    MessageTemplatePart::Text(" on this target"),
];

const BINDING_CONFLICTING_MODULE_EXPORT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("module export name "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" conflicts with another declaration"),
];

const BINDING_INVALID_MODULE_EXPORT_TARGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("name "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" cannot be re-exported"),
];

const BINDING_INVALID_BOX_STORAGE_POLICY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("box storage policy "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" must contain exactly one type inside the brackets"),
];

const BINDING_GENERIC_ARGUMENT_COUNT_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("generic argument count for "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" does not match its declaration: expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedCount),
    MessageTemplatePart::Text(", received "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
];

const BINDING_PANIC_ARGUMENT_COUNT_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("panic expects one message argument, received "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
];

const BINDING_NAMED_PANIC_ARGUMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("panic does not accept named argument "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const NOTE_PANIC_REQUIRES_ONE_MESSAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "provide exactly one message expression compatible with string",
)];

const NOTE_PANIC_MESSAGE_REQUIRES_POSITIONAL_ARGUMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "pass the message as a positional argument",
)];

const BINDING_GENERIC_APPLICATION_REQUIRES_NAME: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("generic arguments cannot be applied to "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" because it is not a declaration name"),
];

const BINDING_SELF_OUTSIDE_TYPE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" is used outside a type, trait or implementation"),
];

const NOTE_NAME_INPUT_AFTER_OLD: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "name an input after it, such as `old.self` or `old.` and the name of a parameter",
)];

const NOTE_WRITE_PATH_FROM_OLD: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("write "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" instead"),
];

const NOTE_KEEP_EARLIER_VALUE_IN_BODY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a check at runtime would need a copy of the earlier value, so keep that value in a local at the start of the body and assert the condition there",
)];

const NOTE_SELF_MEMBER_BELONGS_TO_OLD: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "`old.self` is available only in `ensures(...)`, where it is what `self` was when the body started",
)];

const NOTE_YIELD_BELONGS_TO_REGION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a `yield` gives its value to a generator, a `match` arm or a block whose value is used, so use `return` to give a value to the caller",
)];

const NOTE_LOOP_CONTROL_BELONGS_TO_LOOP: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "it needs a loop in the same function or lambda body, so use `return` to leave the body",
)];

const NOTE_KEYWORD_COVERS_WHOLE_EXPRESSION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "`trusted`, `try`, `await` and `catch` cover the whole expression after them, so use parentheses to show what the operator before them applies to",
)];

const NOTE_SELF_REQUIRES_ENCLOSING_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Self refers to the enclosing type, trait or implementation, so use it only inside one",
)];

const NOTE_GENERIC_APPLICATION_REQUIRES_DECLARED_NAME: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "apply generic arguments directly to a generic type or trait name",
)];

const BINDING_GENERIC_ARGUMENT_MUST_BE_TYPE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("generic argument "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" must be a type"),
];

const NOTE_GENERIC_ARGUMENT_COUNT_MUST_MATCH: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "supply one generic argument for each declared generic parameter",
)];

const BINDING_GENERIC_ARGUMENT_MUST_BE_CONSTANT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("generic argument "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" must be a constant"),
];

const NOTE_GENERIC_ARGUMENT_REQUIRES_CONSTANT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "replace this argument with a constant value, such as 4 or the name of a constant",
)];

const NOTE_GENERIC_ARGUMENT_REQUIRES_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "replace this argument with a type, such as bool or a declared type name",
)];

const BINDING_MALFORMED_DIRECTIVE_ARGUMENT: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("directive argument is malformed")];

const CHECKING_DUPLICATE_MODULE_CONTRIBUTION_DIRECTIVE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("duplicate "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
    MessageTemplatePart::Text(" directive"),
];

const CHECKING_INVALID_STORED_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::StoredTypeProblem,
)];

const CHECKING_RECURSIVE_TYPE_REPRESENTATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a value of this type would hold another value of the same type, so it would have no finite size",
)];

const CHECKING_INVALID_LAYOUT_DIRECTIVE: &[MessageTemplatePart] =
    &[MessageTemplatePart::Arg(DiagnosticArgName::LayoutProblem)];

const CHECKING_INVALID_COPY_CONTRACT: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::CopyContractProblem,
)];

const CHECKING_INVALID_UNION_TAG: &[MessageTemplatePart] =
    &[MessageTemplatePart::Arg(DiagnosticArgName::UnionTagProblem)];

const CHECKING_INCOMPLETE_LIFECYCLE_STORAGE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("ownership cannot end for a partially moved value of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" because its lifecycle requires a complete value"),
];

const CHECKING_USE_OF_MOVED_STORAGE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" was already moved"),
];

const CHECKING_CONFLICTING_BORROW: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::StorageAccess),
    MessageTemplatePart::Text(" while a borrow of it is in use"),
];

const CHECKING_MISSING_MUTATION_AUTHORITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::StorageAccess),
    MessageTemplatePart::Text(" here, because the code has no mutable access to it"),
];

const CHECKING_ABSENT_VALUE_WITHOUT_NULLABLE_TYPE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a value of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(" can't be `none`"),
];

const NOTE_NULLABLE_TYPE_REQUIRED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("Only a type with `?` can be `none`. Write "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(" as the type when the value can be missing."),
];

const NOTE_TEST_ENTRY_REQUIREMENTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Nothing calls a test function with values. Write it without parameters and without a result type, or with the result type `Result<unit, E>`. It can be `async`.",
)];

const CHECKING_UNSIZED_VALUE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" has the type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(", which has no fixed size"),
];

const CHECKING_MISSING_STORAGE_OWNERSHIP: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::StorageAccess),
    MessageTemplatePart::Text(", because the code doesn't own it"),
];

const CHECKING_INACTIVE_UNION_PAYLOAD: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::StorageAccess),
    MessageTemplatePart::Text(", because the union may have another variant here"),
];

const CHECKING_ABSENT_NULLABLE_VALUE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::StorageAccess),
    MessageTemplatePart::Text(", because the nullable may hold nothing here"),
];

const CHECKING_ESCAPING_STORAGE_DEPENDENCY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this value borrows storage that ends before it does",
)];

const CHECKING_UNDECLARED_RESULT_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the result keeps a borrow that is only lent for this call",
)];

const CHECKING_MISPLACED_TRUSTED_ISOLATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "`trusted isolated(...)` is allowed only in `ensures` of a `trusted` declaration",
)];

const CHECKING_BROKEN_ISOLATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this stores a borrow where an `isolated(...)` postcondition of the declaration says that nothing points into its storage",
)];

const CHECKING_ISOLATION_NOT_PROVEN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("this call requires isolated storage, but something that it can reach may point into "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_ISOLATION_PROMISE_NOT_PROVEN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the body doesn't show that "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" holds after the call, because something may already point into the storage"),
];

const CHECKING_MISSING_TRUST_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this operation relies on trust and has no `trusted` in front of it",
)];

const CHECKING_REDUNDANT_TRUST_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this `trusted` covers no operation that relies on trust",
)];

const CHECKING_CIRCULAR_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this stores a borrow in storage that the same borrow reaches",
)];

const CHECKING_BORROWED_PART_ENDS_FIRST: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a part of this value borrows another part that ends before it",
)];

const CHECKING_HIDDEN_BORROW_STORE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this stores a borrow behind another borrow that generic code can't see",
)];

const CHECKING_HIDDEN_CALLABLE_STORE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this function may store a borrow behind another borrow that generic code can't see",
)];

const CHECKING_UNRESTORED_RAW_MOVE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("this may move a value of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" out of storage that still needs it"),
];

const CHECKING_STORED_LENT_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this stores a borrow where it outlives the call that it is only lent to",
)];

const CHECKING_MISSING_TRAIT_FULFILLMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trait implementation does not fulfill "),
    MessageTemplatePart::Arg(DiagnosticArgName::TraitMemberName),
];

const CHECKING_EXTRA_TRAIT_FULFILLMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trait has no member named "),
    MessageTemplatePart::Arg(DiagnosticArgName::TraitMemberName),
];

const CHECKING_INCOMPATIBLE_TRAIT_FULFILLMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trait fulfillment of "),
    MessageTemplatePart::Arg(DiagnosticArgName::TraitMemberName),
    MessageTemplatePart::Text(" is incompatible: "),
    MessageTemplatePart::Arg(DiagnosticArgName::TraitFulfillmentMismatch),
];

const CHECKING_DUPLICATE_TRAIT_FULFILLMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trait member is fulfilled more than once: "),
    MessageTemplatePart::Arg(DiagnosticArgName::TraitMemberName),
];

const CHECKING_OVERLAPPING_IMPLEMENTATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("implementation of "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(" for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" overlaps another implementation for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConflictingType),
];

const CHECKING_UNGROUPED_IMPLEMENTATION_OVERLOADS: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("implementation of "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(" for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" conflicts with the implementation for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConflictingType),
    MessageTemplatePart::Text(", which is outside its overload family"),
];

const CHECKING_INVALID_IMPLEMENTATION_OVERLOAD_HEADER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("implementation overload header is invalid: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ImplementationOverloadProblem),
];

const CHECKING_INVALID_IMPLEMENTATION_OVERLOAD_ARM: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("implementation overload arm is invalid: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ImplementationOverloadProblem),
];

const CHECKING_DUPLICATE_IMPLEMENTATION_OVERLOAD_ARM: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("implementation overload arm is duplicated: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ImplementationOverloadProblem),
];

const CHECKING_INVALID_CALLABLE_OVERLOAD_ARM: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("callable overload arm is invalid: "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableOverloadProblem),
];

const CHECKING_DUPLICATE_CALLABLE_OVERLOAD_ARM: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("callable overload arm is duplicated: "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableOverloadProblem),
];

const CHECKING_CONFLICTING_CALLABLE_OVERLOAD_FAMILY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("callable overload family membership conflicts: "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableOverloadProblem),
];

const CHECKING_CONFLICTING_CALLABLE_OVERLOAD_SIGNATURE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("callable overload signatures conflict: "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableOverloadProblem),
];

const CHECKING_MISSING_FOREIGN_CALLABLE_DIRECTIVE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("foreign callable requires "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedSyntaxKind),
];

const CHECKING_FOREIGN_CALLABLE_REQUIRES_TRUSTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::CallableAbi),
    MessageTemplatePart::Text(" foreign callable is not declared trusted"),
];

const CHECKING_FOREIGN_CALLABLE_REQUIRES_CAPABILITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("foreign callable requires capability "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_FOREIGN_CALLABLE_EXECUTION_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("asynchronous callable cannot cross the "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableAbi),
    MessageTemplatePart::Text(" ABI boundary"),
];

const CHECKING_VARIADIC_CALLABLE_CONTRACT_UNSUPPORTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "variadic calls require one or more fixed parameters and a synchronous foreign ABI contract",
)];

const CHECKING_CALLABLE_ADDRESS_TYPE_UNSUPPORTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "callable address operations require an ABI-qualified callable type",
)];

const CHECKING_EXTERN_STATIC_SURFACE_UNSUPPORTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "extern static declarations use trusted concrete storage with a type and no initializer",
)];

const CHECKING_EXPORTED_STATIC_SURFACE_UNSUPPORTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "exported static declarations use one concrete Bray-owned storage definition",
)];

const CHECKING_NATIVE_STATIC_TYPE_UNSUPPORTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "native static storage uses a complete foreign data representation or an incomplete pointee type",
)];

const CHECKING_THREAD_LOCAL_STATIC_MAIN_THREAD_TYPE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(
        " can only exist on the main thread, but a thread-local static has an instance on every thread",
    ),
];

const CHECKING_FIXED_LAYOUT_QUERY_TYPE_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::MemoryOperation),
    MessageTemplatePart::Text(" requires a complete fixed-size type"),
];

const CHECKING_TRAILING_LAYOUT_QUERY_TYPE_UNSUPPORTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "trailing layout determination requires a C-layout product with one final flexible field",
)];

const CHECKING_MEMORY_POINTEE_TYPE_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::MemoryOperation),
    MessageTemplatePart::Text(" requires a complete fixed-size pointee type"),
];

const CHECKING_TAGLESS_UNION_PATTERN_REQUIRES_VARIANT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "tagless union patterns require the subject's exact active variant to be known or explicitly trusted",
)];

const CHECKING_FOREIGN_ABI_TYPE_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" cannot cross the "),
    MessageTemplatePart::Arg(DiagnosticArgName::CallableAbi),
    MessageTemplatePart::Text(" ABI boundary"),
];

const CHECKING_PLATFORM_SERVICE_SIGNATURE_MISMATCH: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::PlatformServiceSignatureProblem,
)];

const CHECKING_INVALID_NATIVE_LINK_DIRECTIVE: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::NativeLinkDirectiveProblem,
)];

const CHECKING_INVALID_NATIVE_SYMBOL_DIRECTIVE: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::NativeSymbolDirectiveProblem,
)];

const CHECKING_DUPLICATE_NATIVE_SYMBOL: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native symbol is declared more than once: "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
];

const CHECKING_UNAVAILABLE_NATIVE_LINK_INPUT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("native link input is unavailable for the selected target: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_UNDECLARED_TRUSTED_CAPABILITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trusted capability is used but not declared: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_UNUSED_TRUSTED_CAPABILITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trusted capability is declared but not used: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_TRUSTED_CAPABILITY_REQUIRES_TRUSTED_CALLABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trusted capability requires a trusted callable: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_AWAIT_OUTSIDE_ASYNC_CALLABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "await is used in a synchronous callable body",
)];

const CHECKING_TASK_START_OUTSIDE_ASYNC_CALLABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a future is started in a synchronous callable body",
)];

const CHECKING_ENTRYPOINT_NOT_ALLOWED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the entrypoint directive is not allowed on a "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductKind),
];

const CHECKING_MISSING_ENTRYPOINT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a program needs a function to start with",
)];

const CHECKING_DUPLICATE_ENTRYPOINT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("executable product has "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
    MessageTemplatePart::Text(" entry points"),
];

const CHECKING_ENTRY_CANNOT_BE_GENERIC: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "an entry function can't have generic parameters",
)];

const CHECKING_ENTRY_CANNOT_TAKE_PARAMETERS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "an entry function can't have parameters",
)];

const CHECKING_INVALID_ENTRYPOINT_RESULT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("an entry function can't return "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_INVALID_TEST_RESULT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a test function can't return "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_INVALID_TEST_ENTRY_DIRECTIVE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("@test on a function uses unsupported form "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" with argument count "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
];

const CHECKING_INVALID_TEST_MODULE_DIRECTIVE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("@test on a module uses unsupported form "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
    MessageTemplatePart::Text(" with argument count "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
];

const CHECKING_DUPLICATE_TEST_IDENTITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("test declaration path is used more than once: "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
];

const CHECKING_ENTRY_CANNOT_BE_CONSTANT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "an entry function can't be `const`",
)];

const CHECKING_ENTRY_CANNOT_REQUIRE_TRUST: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "an entry function can't require a trusted condition from its caller",
)];

const CHECKING_EXPORT_DEPENDS_ON_INTERNAL_DECLARATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("public declaration exposes internal declaration "),
    MessageTemplatePart::Arg(DiagnosticArgName::InterfaceSymbolIdentity),
];

const EMISSION_MISSING_CONTRIBUTION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("missing required "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" content"),
];

const EMISSION_INVALID_CONTRIBUTION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" content does not match the output request"),
];

const EMISSION_ARTIFACT_READ_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not read "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" content: "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const EMISSION_ARTIFACT_OPEN_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not open "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" output "),
    MessageTemplatePart::Arg(DiagnosticArgName::OutputSink),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const EMISSION_ARTIFACT_WRITE_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not write "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" output "),
    MessageTemplatePart::Arg(DiagnosticArgName::OutputSink),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const EMISSION_ARTIFACT_FLUSH_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not flush "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" output "),
    MessageTemplatePart::Arg(DiagnosticArgName::OutputSink),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const EMISSION_ARTIFACT_COMMIT_FAILED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not commit "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" output "),
    MessageTemplatePart::Arg(DiagnosticArgName::OutputSink),
    MessageTemplatePart::Text(": "),
    MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
];

const EMISSION_MANAGED_PUBLICATION_UNSUPPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" targets filesystem output "),
    MessageTemplatePart::Arg(DiagnosticArgName::OutputSink),
    MessageTemplatePart::Text(", which does not support atomic managed product publication"),
];

const EMISSION_GENERATION_COLLISION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" conflicts with different content at "),
    MessageTemplatePart::Arg(DiagnosticArgName::OutputSink),
];

const EMISSION_GENERATION_MANIFEST_INVALID: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("managed generation manifest for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" is invalid at "),
    MessageTemplatePart::Arg(DiagnosticArgName::OutputSink),
];

const EMISSION_ARTIFACT_DIGEST_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" declared digest "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedArtifactDigest),
    MessageTemplatePart::Text(", but content digest was "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualArtifactDigest),
];

const EMISSION_ARTIFACT_LENGTH_MISMATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactKind),
    MessageTemplatePart::Text(" artifact "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactOrdinal),
    MessageTemplatePart::Text(" declared "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedByteCount),
    MessageTemplatePart::Text(" bytes, but content contained "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualByteCount),
    MessageTemplatePart::Text(" bytes"),
];

const LEXICAL_INVALID_CHARACTER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("invalid character "),
    MessageTemplatePart::Arg(DiagnosticArgName::Character),
];

const LEXICAL_MISPLACED_BOM: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "byte order mark is not at the start of the source",
)];

const LEXICAL_LONE_CARRIAGE_RETURN: &[MessageTemplatePart] = &[MessageTemplatePart::Text("lone carriage return")];

const LEXICAL_NON_ASCII_IDENTIFIER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("non-ASCII identifier character "),
    MessageTemplatePart::Arg(DiagnosticArgName::Character),
];

const LEXICAL_INVALID_IDENTIFIER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("invalid identifier "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
];

const LEXICAL_STAR_AFTER_TARGET_SELECTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "`.*` can't be directly followed by `*`",
)];

const LEXICAL_MALFORMED_NUMERIC_LITERAL: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("malformed numeric literal")];

const LEXICAL_INVALID_NUMERIC_SUFFIX: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("invalid numeric literal suffix in "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
];

const LEXICAL_MALFORMED_CHARACTER_LITERAL: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("malformed character literal")];

const LEXICAL_UNTERMINATED_CHARACTER_LITERAL: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("unterminated character literal")];

const LEXICAL_UNTERMINATED_STRING_LITERAL: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("unterminated string literal")];

const LEXICAL_TEXT_AFTER_OPENING_QUOTES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a line break must follow the opening quotes of a string literal over several lines",
)];

const LEXICAL_TEXT_BEFORE_CLOSING_QUOTES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the closing quotes of a string literal over several lines need a line of their own",
)];

const LEXICAL_MISSING_STRING_INDENTATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a line of a string literal doesn't have the indentation of the closing quotes",
)];

const LEXICAL_UNESCAPED_TEMPLATE_BRACE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a brace in the text of a template literal needs an escape",
)];

const LEXICAL_UNKNOWN_ESCAPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("unknown escape sequence")];

const LEXICAL_INVALID_UNICODE_ESCAPE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("invalid Unicode escape "),
    MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
];

const LEXICAL_UNTERMINATED_BLOCK_COMMENT: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("unterminated block comment")];

const SYNTAX_EXPECTED_TOKEN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedSyntaxKind),
    MessageTemplatePart::Text(" but found "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
];

const SYNTAX_EXPECTED_EXPRESSION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedSyntaxKind),
];

const SYNTAX_UNEXPECTED_TOKEN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("unexpected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
];

const SYNTAX_UNEXPECTED_EOF: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("unexpected end of file while expecting "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedSyntaxKind),
];

const DECLARATION_DUPLICATE_NAME: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("duplicate declaration of "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
];

const DECLARATION_CONFLICTING_MODULE_VISIBILITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("module "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(" has conflicting visibility: expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedVisibility),
    MessageTemplatePart::Text(", found "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualVisibility),
];

const DECLARATION_CONFLICTING_MODULE_TRUST: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("module "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(" has conflicting trust state: expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedModuleTrust),
    MessageTemplatePart::Text(", found "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualModuleTrust),
];

const DECLARATION_TRUSTED_OUTSIDE_TRUSTED_MODULE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("module "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(" contains a trusted declaration, but isn't a trusted module"),
];

const DECLARATION_TRUSTED_MODULE_WITHOUT_TRUSTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("trusted module "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(
        " contains no trusted declaration and uses no internal declaration of another package's trusted module",
    ),
];

const DECLARATION_TRUSTED_MODULE_NOT_ACCEPTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("this build does not accept the trusted module "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(" of package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualPackageIdentity),
];

const DECLARATION_INTERNAL_USE_OUTSIDE_TRUSTED_MODULE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("only a trusted module can use "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(", because it is internal to the trusted module "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(" of another package"),
];

const DECLARATION_DUPLICATE_MODIFIER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("duplicate "),
    MessageTemplatePart::Arg(DiagnosticArgName::ModifierKind),
    MessageTemplatePart::Text(" modifier"),
];

const DECLARATION_INCOMPATIBLE_MODIFIERS: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ModifierKind),
    MessageTemplatePart::Text(" and "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConflictingModifierKind),
    MessageTemplatePart::Text(" modifiers cannot be combined"),
];

const DECLARATION_INVALID_MODIFIER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ModifierKind),
    MessageTemplatePart::Text(" modifier is not valid on this declaration"),
];

const DECLARATION_BODY_REQUIRED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
    MessageTemplatePart::Text(" requires a body"),
];

const DECLARATION_BODY_NOT_ALLOWED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
    MessageTemplatePart::Text(" cannot have a body"),
];

const DECLARATION_DUPLICATE_DIRECTIVE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("duplicate "),
    MessageTemplatePart::Arg(DiagnosticArgName::DirectiveKind),
    MessageTemplatePart::Text(" directive"),
];

const DECLARATION_INCOMPATIBLE_DIRECTIVES: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::DirectiveKind),
    MessageTemplatePart::Text(" and "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConflictingDirectiveKind),
    MessageTemplatePart::Text(" directives cannot be combined"),
];

const DECLARATION_INVALID_DIRECTIVE_TARGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::DirectiveKind),
    MessageTemplatePart::Text(" directive is not valid on this declaration"),
];

const SYNTAX_INVALID_DIRECTIVE_TARGET: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::DirectiveKind),
    MessageTemplatePart::Text(" directive is not valid before this syntax form"),
];

const DECLARATION_INVALID_PARAMETER_ORDER: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "parameters and payload fields with `pos` must come before the ones without it",
)];

const DECLARATION_INVALID_MEMBER_PLACEMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
    MessageTemplatePart::Text(" is not valid in this container"),
];

const DECLARATION_DUPLICATE_LIFECYCLE_SLOT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "lifecycle declaration conflicts with an earlier declaration",
)];

const BINDING_UNRESOLVED_NAME: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("could not resolve "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const BINDING_RUNTIME_VALUE_IN_CONSTANT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a constant expression can't read "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(", because its value exists only while the program runs"),
];

const BINDING_ENCLOSING_VALUE_IN_LAMBDA: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a lambda can't use "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" of the function around it"),
];

const BINDING_NAME_ALREADY_DEFINED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("name is already defined: "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const BINDING_INCOHERENT_ALTERNATIVE_PATTERN: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "alternative patterns must bind the same names",
)];

const CHECKING_INCOMPATIBLE_EXPRESSION_TYPE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(", but found "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_DIFFERENT_VALUE_TYPES: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("these values must have the same type, but found "),
    MessageTemplatePart::Arg(DiagnosticArgName::FirstValueType),
    MessageTemplatePart::Text(" and "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_MISSING_VIEW_IMPLEMENTATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a value of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" cannot be used as "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(", because the type does not implement the trait"),
];

const CHECKING_UNITERABLE_SOURCE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot iterate over a value of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(", because the type does not implement `Iterable`"),
];

const CHECKING_TYPE_LACKS_TRAIT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" doesn't implement "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(", which is needed here"),
];

const CHECKING_UNMET_VIEW_REFINEMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a value of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" cannot be used as "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
    MessageTemplatePart::Text(", because the type does not meet the trait refinement"),
];

const CHECKING_IMPLEMENTATION_NOT_IMPORTED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the implementation "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(" for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" is not imported"),
];

const CHECKING_FOREIGN_INHERENT_IMPLEMENTATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("this package can't add members to "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_UNDETERMINED_IMPLEMENTATION_PARAMETER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("this use of "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" doesn't determine "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(", a parameter of the selected implementation"),
];

const CHECKING_INVALID_CONSTRUCTOR_RESULT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a constructor must return `Self`, `Self?` or `Result<Self, E>`, not "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_UNDECIDED_GENERIC_ARGUMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("the arguments of this call don't decide the generic parameter "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
];

const CHECKING_INCOMPATIBLE_PATTERN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("pattern is incompatible with "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_REFUTABLE_PATTERN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("pattern can reject values of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_BINDING_IN_PATTERN_TEST: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a `matches` pattern cannot introduce a binding",
)];

const NOTE_MATCH_PAYLOAD_FIELDS_BY_NAME: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "write each payload field by its name, as in `Circle(radius)` or `Circle(radius = 1)`. Only fields that the union declares with `pos` can be written without a name. Leave out the other fields with `..`",
)];

const NOTE_MATCH_PRESENT_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the matched value can be `none`. Write `?` before the variant to match the value when there is one, as in `?Circle(_)`",
)];

const NOTE_PATTERN_TEST_MUST_NOT_BIND: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "replace the binding with `_`, or use `if let` or `while let` to use the matched value",
)];

const CHECKING_NON_EXHAUSTIVE_MATCH: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("match coverage is incomplete: "),
    MessageTemplatePart::Arg(DiagnosticArgName::PatternCoverage),
];

const CHECKING_UNREACHABLE_MATCH_ARM: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("match arm is unreachable because "),
    MessageTemplatePart::Arg(DiagnosticArgName::PatternUnreachability),
];

const CHECKING_UNREACHABLE_PATTERN_ALTERNATIVE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("pattern alternative is unreachable because "),
    MessageTemplatePart::Arg(DiagnosticArgName::PatternUnreachability),
];

const CHECKING_CANNOT_INFER_EXPRESSION_TYPE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("cannot infer the type of this "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpressionCategory),
];

const CHECKING_RANGE_ELEMENT_TYPE_MUST_BE_INTEGER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("range elements and bounds must use one integer type, but found "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_NO_COMPATIBLE_PROPAGATION_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::PropagationProblem,
)];

const CHECKING_INVALID_CONSTANT_EXPRESSION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("this "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpressionCategory),
    MessageTemplatePart::Text(" cannot be evaluated as a compile-time constant"),
];

const CHECKING_NON_MATERIALIZABLE_CONSTANT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("a constant cannot materialize a value of type "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
    MessageTemplatePart::Text(" without runtime ownership"),
];

const CHECKING_INVALID_CONSTANT_OPERATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("compile-time "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConstantOperation),
    MessageTemplatePart::Text(" is not defined for these operands"),
];

const CHECKING_ARRAY_GENERATOR_CARDINALITY_NOT_PROVABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Arg(
    DiagnosticArgName::ArrayGeneratorCardinalityProblem,
)];

const CHECKING_CONSTANT_LITERAL_NOT_REPRESENTABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("literal value cannot be represented by "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const CHECKING_CONSTANT_EVALUATION_STEP_LIMIT_EXCEEDED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("constant evaluation requires "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
    MessageTemplatePart::Text(" operations, exceeding the limit of "),
    MessageTemplatePart::Arg(DiagnosticArgName::MaximumCount),
];

const CHECKING_CONSTANT_CALL_DEPTH_LIMIT_EXCEEDED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("constant evaluation nests "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
    MessageTemplatePart::Text(" calls, exceeding the limit of "),
    MessageTemplatePart::Arg(DiagnosticArgName::MaximumCount),
];

const CHECKING_CONSTANT_INTEGER_SIZE_LIMIT_EXCEEDED: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("compile-time "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConstantOperation),
    MessageTemplatePart::Text(" requires an integer with "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualCount),
    MessageTemplatePart::Text(" bits, exceeding the limit of "),
    MessageTemplatePart::Arg(DiagnosticArgName::MaximumCount),
];

const CHECKING_CYCLIC_CONSTANT_DEFINITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "constant definition depends on itself through a cycle",
)];

const CHECKING_CONSTANT_EVALUATION_PANICS: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("evaluating this constant panics")];

const CHECKING_CONSTANT_DIVISION_BY_ZERO: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("compile-time "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConstantOperation),
    MessageTemplatePart::Text(" divides by zero"),
];

const CHECKING_CONSTANT_VALUE_NOT_REPRESENTABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("result of compile-time "),
    MessageTemplatePart::Arg(DiagnosticArgName::ConstantOperation),
    MessageTemplatePart::Text(" cannot be represented by "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
];

const BINDING_AMBIGUOUS_NAME: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("name "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" is ambiguous"),
];

const BINDING_UNDECLARED_DEPENDENCY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("path "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" has no matching using declaration"),
];

const BINDING_UNUSED_USING: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("using declaration for "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" is unused"),
];

const NOTE_REMOVE_UNUSED_USING: &[MessageTemplatePart] = &[MessageTemplatePart::Text("remove this using declaration")];

const BINDING_UNREAD_VARIABLE: &[MessageTemplatePart] = &[
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" is never read"),
];

const CHECKING_UNREAD_STORE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("the stored value is never read")];

const NOTE_RETURN_REQUIRED_RESULT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Return the declared result on every path that completes normally.",
)];

const NOTE_RESOLVE_FINALIZATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Finish the value before this point with an operation that consumes it, such as `close()`, and handle its error, or move the value to another owner.",
)];

const NOTE_CALL_FINISHING_METHOD: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("Call "),
    MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
    MessageTemplatePart::Text(
        " on the value before this point. After that call, its end can't return an error. You can also move the value to another owner.",
    ),
];

const NOTE_REQUIRE_DISPOSABLE_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Generic code can also accept only types whose values can end anywhere. For a type parameter `T`, add `with(disposable<T>())`.",
)];

const NOTE_REMOVE_UNREAD_STORE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "remove it, or read the variable with `_ = name;` before its value is replaced or dropped",
)];

const NOTE_DISCARD_UNREAD_VARIABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "remove it, or show that the program does not need the value: in a pattern, write `_` instead of the name, or `name = _` for a field, and for a parameter write `_ = name;`",
)];

const NOTE_MODULE_DEPENDENCY_REQUIRES_USING: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "declare the referenced package, module or declaration with using in this module",
)];

const BINDING_INACCESSIBLE_NAME: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("name "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" is not visible here"),
];

const BINDING_WRONG_NAME_KIND: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("name "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" does not refer to a "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedNameKind),
];

const NOTE_SOURCE_FILE_MUST_BE_READABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "source files must be readable before compilation",
)];

const NOTE_SOURCE_MUST_BE_UTF8: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "source inputs must be valid UTF-8",
)];

const NOTE_SOURCE_MUST_MATCH_FORMATTER_OUTPUT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "format checks require the source to match `bray fmt` output",
)];

const NOTE_SOURCE_IDS_ARE_COMPACT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "source IDs use compact 32-bit storage",
)];

const NOTE_SOURCE_TEXT_OFFSETS_ARE_COMPACT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "source byte offsets use compact 32-bit storage",
)];

const NOTE_SOURCE_INPUT_REQUIRED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "provide at least one source input",
)];

const NOTE_SOURCE_INPUT_NEEDS_STABLE_IDENTITY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "source input order must fit in a stable source identity",
)];

const NOTE_WORKER_BUDGET_MUST_BE_POSITIVE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use a worker count greater than zero",
)];

const NOTE_PACKAGE_IDENTITY_MUST_BE_VALID: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use a non-reserved lowercase name or dot-separated names, starting each name with a letter and using only letters, digits, underscores, or hyphens",
)];

const NOTE_PACKAGE_VERSION_MUST_BE_VALID: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "declare a Semantic Versioning value such as 1.2.3, or inherit a version declared by the workspace",
)];

const NOTE_CHARACTER_NOT_ACCEPTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "remove this character or replace it with valid Bray syntax",
)];

const NOTE_BOM_ONLY_ALLOWED_AT_START: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a UTF-8 byte order mark is accepted only at the beginning of a source unit",
)];

const NOTE_LINE_BREAKS_MUST_BE_LF_OR_CRLF: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "line breaks must be LF or CRLF outside block comments",
)];

const NOTE_IDENTIFIERS_MUST_BE_ASCII: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "identifiers use ASCII characters",
)];

const NOTE_IDENTIFIER_SPELLING_MUST_BE_VALID: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "identifiers must start with an ASCII letter and continue with ASCII letters, digits, or underscores",
)];

const NOTE_ONLY_IMAGINARY_NUMERIC_SUFFIX: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A number has no type suffix. It takes the type that its place needs, as in `let size: u32 = 10;`, or the one after `as`, as in `10 as u32`. Only `i` for an imaginary number can follow the digits.",
)];

const NOTE_CHARACTER_LITERAL_MUST_CONTAIN_ONE_SCALAR: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "character literals must contain exactly one Unicode scalar value",
)];

const NOTE_CHARACTER_LITERAL_NEEDS_TERMINATOR: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "character literals must be closed",
)];

const NOTE_STRING_LITERAL_NEEDS_TERMINATOR: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("string literals must be closed")];

const NOTE_FOLLOW_MULTILINE_STRING_LAYOUT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Start the text on the line after the opening quotes, and put the closing quotes on a line of their own. Start every other line with the spaces and tabs before the closing quotes. None of this is part of the text. To write three quotes within the text, start with `\\\"`.",
)];

const NOTE_ESCAPE_TEMPLATE_BRACES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Write `\\{` and `\\}` for braces in the text. A value stands between two braces, such as `{name}`. Put a value that starts with a brace in parentheses.",
)];

const NOTE_ESCAPE_MUST_BE_KNOWN: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use one of the supported escape sequences",
)];

const NOTE_UNICODE_ESCAPE_MUST_BE_SCALAR: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Unicode escapes must have one to six hexadecimal digits and denote a Unicode scalar value",
)];

const NOTE_BLOCK_COMMENT_NEEDS_TERMINATOR: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("block comments must be closed")];

const NOTE_CALLABLE_ABI_DIRECTIVE_MUST_NAME_SUPPORTED_ABI: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "callable ABI directives accept exactly one positional ABI name: c or system",
)];

const NOTE_DIRECTIVE_ARGUMENT_MUST_HAVE_COMPLETE_FORM: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "directive arguments must be a complete positional expression or name = expression pair",
)];

const NOTE_INTERFACE_DEPENDENCY_CONTEXT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("while loading package "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedPackageIdentity),
    MessageTemplatePart::Text(" product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedProductIdentity),
    MessageTemplatePart::Text(" from "),
    MessageTemplatePart::Arg(DiagnosticArgName::ArtifactPath),
];
const NOTE_LINK_PLAN_CONTEXT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("while linking product "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualProductIdentity),
    MessageTemplatePart::Text(" for target "),
    MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
    MessageTemplatePart::Text(" with driver "),
    MessageTemplatePart::Arg(DiagnosticArgName::LinkerDriverIdentity),
];
const NOTE_RUNTIME_ARTIFACT_MUST_BE_USABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "select a readable runtime artifact built for the selected target and runtime ABI",
)];
const NOTE_STANDARD_LIBRARY_DEPENDENCY_REQUIRED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "configure a standard-library bundle for the selected target, or supply its compiled 'core' and 'std' dependencies",
)];
const NOTE_ESCAPING_STORAGE_DEPENDENCY_RESOLUTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Use the value while the storage exists, keep the storage in an enclosing scope, or give away a value that borrows nothing from it.",
)];

const NOTE_LIMIT_RESULT_BORROWS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "The declaration of the called function lets its result keep this borrow. When the result comes from another argument, the function can name that one in a `borrows(...)` clause, as in `borrows(&self)`.",
)];

const NOTE_LIMIT_WRITTEN_STORAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "The declaration of the called function lets it store this borrow in what it changes. When it stores it nowhere, the function can name what it changes in a `writes(...)` clause, as in `writes(self.position)`.",
)];

const NOTE_RESULT_BORROW_REQUIRES_DECLARATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "name the input in a borrows clause, on the trait when this implements one, or return an owned value",
)];

const NOTE_NAME_EXTERNAL_IN_BORROWS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Name `external` in the `borrows(...)` clause of the declaration. When this implements a trait member, the trait's declaration has to name it too. The clause also has to name everything else that the result depends on.",
)];

const NOTE_RETURN_EXTERNAL_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A caller can't see that its storage leads outside the program. Return the borrow instead and name `external` in the `borrows(...)` clause of the declaration.",
)];

const NOTE_STORE_VALUE_WITHOUT_BORROWS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Code outside the program can use the borrow after the call, when what it borrows may be gone. Store a value without borrows there, such as a copy.",
)];

const NOTE_STORE_BORROW_ELSEWHERE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "store a copy of the value instead, or keep the borrow in storage that it doesn't lead to",
)];

const NOTE_PUT_BORROWED_PART_FIRST: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the last part of a value ends first, so put the borrowed part before the part that holds the borrow, or keep the borrow in a variable of its own",
)];

const NOTE_STATE_SELF_CONTAINED_OR_OWN_STORAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "add a `self_contained` condition for the type of the value to `with(...)` if it never holds a borrow, or let the \
     implementing type own the storage",
)];

const NOTE_STORE_COPY_OR_OWN_STORAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "store an owned copy of the value instead, or let the implementing type own the storage",
)];

const NOTE_LIMIT_CALLABLE_WRITES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "add `writes()` to the function if it changes nothing, or list only what it changes, or call it from code that knows \
     the types",
)];

const NOTE_CONVERT_CALLABLE_CONTRACT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the function promises more than the expected type states, convert it with `as` and the expected type",
)];

const NOTE_WRITE_MOVED_VALUE_BACK: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "write a value back through the same pointer before the storage is used and before anything that can fail, or let the called function ensure `trusted core.memory.initialized_as` for its pointer",
)];

const NOTE_PASS_ISOLATED_STORAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "pass a value that no other argument can reach, such as a copy in a new local, or state the same `isolated(...)` in the `requires` of the enclosing declaration",
)];

const NOTE_REQUIRE_STATED_ISOLATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "add the same `isolated(...)` to the `requires` of the declaration, and require it of every input whose borrows the body stores there, or remove the postcondition",
)];

const NOTE_VOUCH_IN_TRUSTED_POSTCONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "remove `trusted` in front of `isolated`, or vouch for the condition in `ensures` and mark the declaration `trusted`",
)];

const NOTE_KEEP_ISOLATED_STORAGE_UNREACHED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "store a copy of the value instead, or remove the `isolated(...)` postcondition",
)];

const NOTE_STORED_BORROW_REQUIRES_OWNED_INPUT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "store an owned value instead, or take the borrow inside an owned input",
)];

const NOTE_ASYNCHRONOUS_CALLABLE_REQUIRED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "make the enclosing callable asynchronous or perform this operation from an asynchronous callable",
)];

const NOTE_EXECUTABLE_ENTRYPOINT_REQUIRED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Declare one function `main` in a module, such as `func main()`, or mark the function that starts the program with `@entrypoint`.",
)];

const NOTE_ENTRYPOINT_DIRECTIVE_REQUIRES_EXECUTABLE_PRODUCT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "remove @entrypoint or declare this package product as an executable",
)];

const NOTE_PRODUCT_ENTRY_REQUIREMENTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Nothing calls an entry function with values. Write it as `func main()`, or with the result type `i32` or `Result<unit, E>`. It can be `async`.",
)];

const NOTE_TEST_DIRECTIVE_REQUIREMENTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use @test without arguments, or use @test(serial) on a function",
)];

const NOTE_UNIQUE_TEST_IDENTITY_REQUIRED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "rename one test so every test has a unique module-qualified declaration path",
)];

const NOTE_PUBLIC_DEPENDENCY_REQUIRED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "make the exposed declaration public or remove it from the public declaration's signature or contract",
)];

const NOTE_EXTERNAL_TOOL_EXIT_REQUIRES_CORRECTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "correct the errors reported by the native linker, then build again",
)];

const NOTE_TYPE_INFERENCE_NEEDS_CONSTRAINT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "provide a type annotation or use the expression where an expected type is known",
)];

const NOTE_BLOCK_END_GIVES_UNIT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a block that ends without `yield` has the value `unit`, so use `yield` to give it another value",
)];

const NOTE_IMPLEMENT_TRAIT_OF_VIEW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "implement the trait for this type, or use a value of a type that implements it. An implementation of another package needs a `using` declaration for its module here, and an implementation with a `with(...)` clause only applies where its conditions hold",
)];

const NOTE_GUARD_INTEGER_OPERATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Compare the operands with a bound first, for example in a requirement or an `if`, or use a method of the number that checks, wraps or saturates, such as `checked_add`.",
)];

const NOTE_IMPORT_IMPLEMENTATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "an implementation of another package only counts when a `using` declaration covers it. Add a `using` declaration for its module below the module header",
)];

const NOTE_BOX_DISPOSABLE_VALUE_IN_VIEW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a box of a trait view hides the type of its value, so nothing can wait for the end of the value or handle an error of it. Store a value whose finalizer, if it has one, is synchronous and returns no error. Generic code can state `with(disposable<T>())`",
)];

const NOTE_WRITE_VIEW_OF_TRAIT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this is a trait. For one type that is known when the code is compiled, use a type parameter such as `T` and add `with(T: Trait)`. For a value whose type is only known when the program runs, write a view behind a borrow or a box, such as `&view Trait` or `box view Trait`",
)];

const NOTE_CONSUME_OWNED_VIEW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "a borrow only lends the value of a trait view, and this method takes the value for itself. Call it on a box that owns the value, such as `let owned: box view Trait = box(value)`, and take the box itself instead of a borrow where a function needs to call it",
)];

const NOTE_SHRINK_RECURSIVE_ARGUMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Make each call that leads back to this function pass a smaller argument, such as a part of a value that it received, or an unsigned integer that is one less.",
)];

const NOTE_BOUND_LOOP_COUNTER: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Compare a counter with a bound in the loop condition and move it toward the bound on every pass, as in `while i < n { i += 1; }`. A loop over a cursor ends when the cursor type implements `FiniteIterator`.",
)];

const NOTE_CHECK_BEFORE_PANICKING_OPERATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Check first that this operation can't panic. For example, compare an index with the length before indexing, or establish the asserted requirement of a call with an `if`. A promise can also cover only the inputs on which no panic is reachable, with `when(...)`.",
)];

const NOTE_COMPARE_INDEX_WITH_LENGTH: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Compare the index with the length first: in a condition with `index < values.length() &&` in front of the access, and in a function body with an `if` or a `requires(...)` clause.",
)];

const NOTE_CALL_PROMISING_DECLARATION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("Call only functions that promise "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(
        " here, cleanup included, or add the promise to the `executes(...)` clause of the called function. For a member of a trait, a trait refinement that promises it can be required in the `with(...)` clause instead.",
    ),
];

const NOTE_RETURN_ON_PROMISED_PATHS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Make this path return normally, or limit the promise with `when(...)` to inputs on which the path can't be reached.",
)];

const NOTE_CHANGE_LOCAL_COPY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Change a local copy instead, as in `let mut local = value;`, or remove the promise that rules out this change.",
)];

const NOTE_ESTABLISH_POSTCONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Establish the condition on every path that returns, for example with a branch or with the `ensures(...)` of a function that this calls, or promise less in this `ensures(...)`.",
)];

const NOTE_PROMISE_WHAT_TRAIT_PROMISES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "An implementation promises at least what its trait member promises. Add the missing `executes(...)` property or `ensures(...)` condition to this declaration.",
)];

const NOTE_REMOVE_ASSERTION_UNDER_TOTAL: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Remove the `assert(...)` and make the body establish the condition. A failed check would break the promise to complete normally.",
)];

const NOTE_REMOVE_UNCHECKABLE_ASSERTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Remove the `assert(...)` and state the condition directly. It is then proven where it is needed, like an ordinary condition.",
)];

const NOTE_STATE_PORTABLE_CONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "State the condition only with the parameters, the result, constants and calls of `const` functions or predicates, so that a package interface can describe it.",
)];

const NOTE_NAME_CHANGED_STORAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Name the changed storage in the declaration's `writes(...)` clause, or change a local copy instead.",
)];

const NOTE_ALLOW_UNLIMITED_CODE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Code without a `writes(...)` clause can change every static and `external`. Add `static` and `external` to the declaration's clause, or give the code that runs here a clause.",
)];

const NOTE_STATE_CONDITION_WITHOUT_CYCLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "State the condition without calling a predicate or function that leads back to it, for example by writing out that part of the condition directly.",
)];

const NOTE_ADD_TRUST_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "write `trusted` in front of the operation, or use a `trusted { ... }` block for several operations",
)];

const NOTE_REMOVE_TRUST_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "remove `trusted`. An operation inside a lambda needs its own `trusted` there",
)];

const NOTE_NAME_ARGUMENT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("write "),
    MessageTemplatePart::Arg(DiagnosticArgName::NamedArgument),
];

const NOTE_DECLARE_TRUSTED_CAPABILITY: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("Add "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" to the declaration's `uses(...)` clause."),
];

const NOTE_BORROW_MENTIONED_INPUT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Take the parameter as a borrow if callers need the condition about it afterwards, or state the condition about the result instead.",
)];

const NOTE_REMOVE_OUTSIDE_WRITE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Remove the entry from the `writes(...)` clause, or remove `const` from the function.",
)];

const NOTE_BORROW_ENTRY_SHARED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Write `&` instead of `&mut`, or take the borrow that leads to it as `&mut`.",
)];

const NOTE_NAME_OWNED_ENTRY_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Remove the `&`. Without it, the entry says that the result depends on the borrows that the value holds.",
)];

const NOTE_KEEP_UNIQUE_VALUE_IN_STATIC: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A constant is copied wherever it is used, so its value can't have its own storage or cleanup. Declare a `static` to keep one such value, or create it at run time.",
)];

const NOTE_CONSTANT_MUST_NOT_PANIC: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A constant needs a value. Change its initializer, or the values that the initializer uses, so that no panic runs and every assertion holds.",
)];

const NOTE_BREAK_CONSTANT_CYCLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Compute one of the constants in the cycle without reading the others, for example from literals.",
)];

const NOTE_CONSTANT_OPERATION_NEEDS_ACCEPTED_OPERANDS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Use operands that this built-in operator accepts, for example convert both to the same numeric type first.",
)];

const NOTE_USE_BUILT_IN_IMPLEMENTATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Bray already implements this trait for this type. Remove this implementation and use the built-in one as it is.",
)];

const NOTE_SHOW_ELEMENTS_DIFFER: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Two elements or ranges can be borrowed together when their positions are known to differ, such as inside `if first != second`.",
)];
const NOTE_FINISH_BORROW_BEFORE_ACCESS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Make this access after the last use of the borrow, or work on a copy of the value.",
)];

const NOTE_LET_ONE_VALUE_BORROW_THE_OTHER: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Let only one of the two values borrow the other, so that it can end first.",
)];

const NOTE_MAKE_STORAGE_MUTABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Declare the binding, parameter or method with `mut`, as in `let mut name`, `case ?mut name` or `mut func`, or take a `&mut` borrow instead of a shared one.",
)];

const NOTE_MAKE_FIELD_MUTABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A field on the way to this place isn't declared with `mut`, so it keeps its value. Declare it as in `mut name: string;`, or make a new value of its type.",
)];

const NOTE_WRITE_THROUGH_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "To change the value that the binding borrows, assign through the borrow with `.*`, as in `name.* = value`.",
)];

const NOTE_ASSIGN_TO_NAMED_STORAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "This changes a new value that ends right away, so nothing can read the result. Assign to a binding or a part of one. To change several bindings, assign to each in its own statement.",
)];

const NOTE_BORROW_UNSIZED_STORAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Borrow it with `&` or `&mut`. A slice or a trait view has no fixed size, so it can't be a value of its own.",
)];

const NOTE_TAKE_OWNERSHIP_OR_COPY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Borrow the value, as in `&values[0]`, work on a copy of it, or take ownership of it, for example by taking the parameter by value instead of as a borrow.",
)];

const NOTE_CHECK_ACTIVE_VARIANT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Check which variant is active first, with `match` or `if let`, and use the payload only where that check holds.",
)];

const NOTE_CHECK_VALUE_PRESENCE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Check that the nullable holds a value first, with `match` or `if let`, and use the value only where that check holds.",
)];

const NOTE_FINISH_BEFORE_SYNCHRONOUS_END: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Finish the value before this point with an operation that consumes it, such as `close()`, or make this function `async` so that the value can end here.",
)];

const NOTE_RESTORE_MOVED_PART: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Put a value back into the moved part before the value ends, or move the whole value instead of a part.",
)];

const NOTE_STORE_CLEANUP_VALUE_ELSEWHERE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A destructor can't store a new value that needs its own cleanup in the value that it destroys. Store the new value somewhere else, or end it before the destructor returns.",
)];

const NOTE_LIMIT_DESTRUCTOR_CALL_EFFECTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Pass the call only the parts of the value that it needs, or call a function whose `writes(...)` clause shows that it leaves the value being destroyed as it is.",
)];

const NOTE_BREAK_STATIC_CYCLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Make one static on the cycle stop reading or borrowing the others, for example by computing its value from constants.",
)];

const NOTE_MARK_STATIC_THREAD_LOCAL: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Mark this static `@thread_local`, or make its value stop depending on `@thread_local` statics.",
)];

const NOTE_FIX_STATIC_SELF_REFERENCE_ARGUMENTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Refer from the initializer only to instances of this static whose arguments are fixed values, or remove the reference.",
)];

const NOTE_END_STATIC_ANYWHERE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "No code finishes a static, so give it a type whose values end without waiting or returning an error.",
)];

const NOTE_GUARD_SELF_CONTAINED_CONTENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A static outlives every borrow, so what a `Guarded` in it holds can't hold a borrow. Change the type of the guarded content.",
)];

const NOTE_SHARE_PRODUCT_STATIC: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Every thread can reach a product static. Give it a type that threads can share, or mark it `@thread_local` to give each thread its own.",
)];

const NOTE_KEEP_MAIN_THREAD_STATE_OWNED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Keep main-thread state in a value that the main thread owns, and lend it to the code that needs it.",
)];

const NOTE_MEET_STATIC_CONSTRAINTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Pass arguments that meet every `with(...)` constraint of the static.",
)];

const NOTE_WRITE_GENERIC_ARGUMENTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "write the generic arguments after the name, as in `name<i32>(value)`. The type that the surrounding code expects doesn't decide them",
)];

const NOTE_CALL_NEEDS_TYPE_CONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "The called declaration states this condition in its `with(...)` clause. Pass a value of a type that satisfies it. In generic code, state the condition for your own type parameters, as in `with(transferable<T>())`.",
)];
const NOTE_STATE_CONDITION_FOR_TYPE_PARAMETERS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "State the condition for the type parameters in the `with(...)` clause, as in `with(transferable<T>())`, or remove the condition from this type.",
)];
const NOTE_CHANGE_FIELD_TYPE_OR_STATE_CONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Change the type of the field to one that satisfies the condition, or state the condition for the type parameters in the `with(...)` clause, as in `with(transferable<T>())`.",
)];
const NOTE_IMPLEMENT_FOR_SATISFYING_TYPES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Implement the trait only for types that satisfy the condition, for example by stating it for the type parameters in the `with(...)` clause of the implementation, as in `with(transferable<T>())`.",
)];
const NOTE_MEET_TRAIT_CONSTRAINTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A constraint on `Self` in the `with(...)` clause of a trait applies to every type that implements the trait. Make the type meet it, or state it for the type parameters in the `with(...)` clause of the implementation.",
)];
const NOTE_CONSTRAIN_REFINED_TRAIT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Whether a type meets a refinement depends only on its implementation of the refined trait. State the constraint on that trait, or in the `with(...)` clause of the code that uses the refinement.",
)];
const NOTE_NAME_UNMET_TYPE_CONSTRAINT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("The arguments don't meet the constraint "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(" of the type."),
];

const NOTE_MEET_TYPE_CONSTRAINTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Use type arguments that meet the `with(...)` clause of the type, or state the same constraints in the `with(...)` clause of this declaration.",
)];
const NOTE_MEET_MEMBER_IMPLEMENTATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Use a type that matches the subject and the `with(...)` clause of the implementation that declares the member.",
)];
const NOTE_ADD_BEHAVIOR_OUTSIDE_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A package can add members only to the structs and unions that it declares. Write a function that takes the value, or declare a trait and implement it for this type.",
)];
const NOTE_SEPARATE_OVERLAPPING_IMPLEMENTATIONS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Remove one of the two implementations, narrow the `using` declaration that brings one in, or make them apply to different types.",
)];
const NOTE_GROUP_IMPLEMENTATION_OVERLOADS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Name both implementations and list them in one `overload` declaration for this type and trait.",
)];
const NOTE_LIST_MATCHING_IMPLEMENTATIONS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "List only named implementations of the trait for the type that this overload declaration names.",
)];
const NOTE_LIST_IN_ONE_OVERLOAD_FAMILY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "List the function in only one overload family.",
)];
const NOTE_DISTINGUISH_OVERLOAD_ARMS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Change the parameters of one of the functions so that no call can match both, or remove one of them from the overload family.",
)];
const NOTE_STORE_RECURSIVE_FIELD_INDIRECTLY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Store one field on the cycle behind an indirection, such as `box[Heap] T`, so that the type has a finite size.",
)];
const NOTE_MARK_TRUSTED_PREDICATE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Write `trusted` in front of the call, so that the contract shows that it relies on trusted code.",
)];
const NOTE_DECLARE_OPPOSITE_PREDICATE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Declare a trusted predicate for the opposite, such as `stopped()` next to `running()`, and require that one.",
)];
const NOTE_WRAP_METHOD_IN_LAMBDA: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "call it, or write a lambda that takes the receiver as a parameter and calls the method",
)];
const NOTE_NAME_OVERLOADED_FUNCTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "call it, or name one of the functions that it lists",
)];
const NOTE_COPY_PACKED_VALUE_BEFORE_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Copy the value to a local variable and borrow that variable. To change the original, assign the variable back afterwards.",
)];
const NOTE_PARENTHESIZE_LEADING_BLOCK: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A statement that starts with a block, an `if`, a `match`, a loop or a `with` ends at the closing brace. Put it in parentheses to use its value in a longer expression, as in `(match value { ... }).field`.",
)];

const NOTE_YIELD_FROM_SCOPED_BODY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Yield the value from the body, and leave after the `with`. The `with` then gives the value or the error.",
)];
const NOTE_ADD_ELSE_BODY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Add an else body, or establish that nothing needs it. For an `if`, a requirement or a constraint in a `with(...)` clause can establish that its condition holds.",
)];
const NOTE_END_VALUE_BEFORE_AWAIT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "End the value before the `await`, or state `requires(same_thread_execution())` on this body so that it stays on one thread.",
)];
const NOTE_SHRINK_CURSOR_BEFORE_ELEMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Before `next` or `advance` gives an element, bring the cursor closer to its end. Make an unsigned field smaller, \
     make a slice shorter, add to an index that is below a limit, or take an element from a field whose type implements \
     `FiniteIterator`. A return without an element must not move the cursor away from its end. When the fields don't \
     show how many elements are left, implement `remaining` as a `const` function that returns that number.",
)];
const NOTE_KEEP_REMAINING_EXACT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "When `remaining` returns a number, it must be exact. At zero, `next` must return `none`. Above zero, `next` must \
     return an element, and `remaining` must be one lower afterwards. Return `none` from `remaining` when the exact \
     number isn't known.",
)];
const NOTE_IMPLEMENT_FINITE_ITERATOR: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Implement `FiniteIterator` for the cursor type when its `next` returns `none` after a limited number of elements.",
)];
const NOTE_NEED_TRAIT_FOR_SMALLER_TYPES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Change the `with(...)` clause of the implementation so that it needs the trait only for parts of the implementing type, such as its type parameters, and not for a larger type.",
)];
const NOTE_REFINE_TRAIT_ITSELF: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Name the trait that this refinement refines, and restate its stronger contracts here as well.",
)];
const NOTE_IMPLEMENT_REFINED_TRAIT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Implement the trait that the refinement refines. A type meets the refinement when the declarations of that implementation promise what the refinement states.",
)];
const NOTE_CONSTANT_EXPRESSION_MUST_BE_EVALUABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Use only literals, other constants, values built from them, built-in operators and calls of `const` functions and constructors here.",
)];

const NOTE_CONSTANT_READS_ONLY_CONSTANTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Declare the name with `const`, or as a `const` generic parameter, if its value is known at compile time. Use `let` for a value that the program computes while it runs.",
)];

const NOTE_PASS_VALUE_TO_LAMBDA: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A lambda keeps no values of the function that creates it. Pass the value as an argument, or store it in a struct \
     and give the struct a method.",
)];

const NOTE_CONSTANT_DEFAULT_MUST_BE_EVALUABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "A default of a `const` function's parameter must be a constant expression. Use only literals, other constants, \
     values built from them, built-in operators and calls of `const` functions and constructors, or remove the \
     default and pass the value at each call.",
)];

const NOTE_USE_TARGET_PROPERTIES_IN_GATE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "The condition of a module decides what the package declares. Use only literals, properties under `target`, \
     comparisons, `!`, `&&` and `||` here.",
)];

const NOTE_WRITE_ONE_CONDITION_IN_GATE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Write one condition without a name in `@target(...)`. Combine several conditions with `&&` or `||`.",
)];

const NOTE_REDUCE_CONSTANT_EVALUATION_WORK: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "do less at compile time, for example by computing the value when the program starts",
)];

const NOTE_REPLACE_CONSTANT_RECURSION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use a loop in the constant function instead of a call to itself",
)];

const NOTE_CONTAIN_SAME_OR_SMALLER_TYPES: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "let the type contain itself only with the same or smaller type arguments",
)];

const NOTE_DROP_TOTAL_OR_TAKE_ANOTHER_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the function could call itself through its input forever, so leave out `executes(total)` or let it take another type",
)];

const NOTE_KEEP_SHARED_OWNER_OUTSIDE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "keep the owner outside of what it owns, for example by sending a receiver through a separate channel",
)];

const NOTE_TYPE_LAYOUT_DIRECTIVE_FORMS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "select stable, C-compatible, or transparent layout and use only compatible align, pack, and tag options",
)];

const NOTE_UNION_TAG_DIRECTIVE_FORMS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use one representable integer tag on every variant of an explicitly laid-out union, or omit all explicit variant tags",
)];

const NOTE_COPY_CONTRACT_REQUIREMENTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "`@parts(Copyable)` needs parts that can all be copied, and a type without a destructor, a finalizer, `enter` or `exit`.",
)];

const NOTE_STORED_TYPE_REQUIRES_INDIRECTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "put the value behind a borrow or in a box",
)];
const NOTE_SELECTION_MUST_BE_DISAMBIGUATED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "qualify the intended declaration or make the supplied types select one candidate",
)];

const NOTE_PROPAGATE_NULLABLE_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "for a nullable value, write `?` after it instead, as in `value?`",
)];

const NOTE_PROPAGATE_RESULT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "for a `Result` or a `RunResult`, write `try` before it instead, as in `try value`",
)];

const NOTE_PROPAGATION_BOUNDARY_MUST_MATCH: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Let the function return a `Result` with this error type for `try`, or a nullable for `?`. To handle the case here instead, write `match` or `if let`.",
)];

const NOTE_ARRAY_GENERATOR_MUST_YIELD_ONCE_PER_ELEMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "Yield exactly one element on every path through the body, also on a path that ends with `continue`.",
)];

const NOTE_SELECT_NEWER_CPU: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("CPU "),
    MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
    MessageTemplatePart::Text(
        " and newer ones provide it. Select that CPU for the target if the program doesn't have to run on older machines.",
    ),
];

const NOTE_CALLBACK_STATE_REQUIREMENTS: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use the first context parameter of a trusted C or system ABI callable with a native symbol directive",
)];

const NOTE_REFUTABLE_PATTERN_REQUIRES_CONDITIONAL_CONTEXT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "use this pattern in a match or another conditional pattern context",
)];

pub(crate) const fn severity_template(severity: SeverityKind) -> MessageTemplate {
    match severity {
        SeverityKind::Error => MessageTemplate::new(&[MessageTemplatePart::Text("error")]),
        SeverityKind::Warning => MessageTemplate::new(&[MessageTemplatePart::Text("warning")]),
        SeverityKind::Note => MessageTemplate::new(&[MessageTemplatePart::Text("note")]),
        SeverityKind::Help => MessageTemplate::new(&[MessageTemplatePart::Text("help")]),
    }
}

pub(crate) const fn note_kind(kind: DiagnosticNoteKind) -> RenderedDiagnosticNoteKind {
    match kind {
        DiagnosticNoteKind::SourceIdsAreCompact
        | DiagnosticNoteKind::SourceTextOffsetsAreCompact
        | DiagnosticNoteKind::BomOnlyAllowedAtStart
        | DiagnosticNoteKind::IdentifiersMustBeAscii
        | DiagnosticNoteKind::OnlyImaginaryNumericSuffix
        | DiagnosticNoteKind::CharacterLiteralMustContainOneScalar
        | DiagnosticNoteKind::UnicodeEscapeMustBeScalar
        | DiagnosticNoteKind::InterfaceDependencyContext
        | DiagnosticNoteKind::LinkPlanContext
        | DiagnosticNoteKind::NameUnmetTypeConstraint
        | DiagnosticNoteKind::DocumentFailureLocation
        | DiagnosticNoteKind::FalseAssertedCondition
        | DiagnosticNoteKind::TypeWithoutMember
        | DiagnosticNoteKind::TypeParameterWithoutMember
        | DiagnosticNoteKind::AskForTraitWithMember
        | DiagnosticNoteKind::SupplyInput
        | DiagnosticNoteKind::TypeWithoutEnter => RenderedDiagnosticNoteKind::Note,
        _ => RenderedDiagnosticNoteKind::Help,
    }
}

// rust-style: allow(function-too-large, reason = "the locale diagnostic catalog is intentionally one exhaustive flat mapping")
pub(crate) const fn diagnostic_template(kind: DiagnosticKind) -> MessageTemplate {
    match kind {
        DiagnosticKind::SourceFileReadFailed => MessageTemplate::new(SOURCE_FILE_READ_FAILED),
        DiagnosticKind::SourceInvalidUtf8 => MessageTemplate::new(SOURCE_INVALID_UTF8),
        DiagnosticKind::SourceTooManyInputs => MessageTemplate::new(SOURCE_TOO_MANY_INPUTS),
        DiagnosticKind::SourceTextTooLarge => MessageTemplate::new(SOURCE_TEXT_TOO_LARGE),
        DiagnosticKind::RequestMissingSourceInput => MessageTemplate::new(REQUEST_MISSING_SOURCE_INPUT),
        DiagnosticKind::RequestInvalidSourceInput => MessageTemplate::new(REQUEST_INVALID_SOURCE_INPUT),
        DiagnosticKind::RequestReservedPackageIdentity => MessageTemplate::new(REQUEST_RESERVED_PACKAGE_IDENTITY),
        DiagnosticKind::RequestStandardLibraryPackageIdentityRequired => {
            MessageTemplate::new(REQUEST_STANDARD_LIBRARY_PACKAGE_IDENTITY_REQUIRED)
        }
        DiagnosticKind::PackageArtifactReadFailed => MessageTemplate::new(PACKAGE_ARTIFACT_READ_FAILED),
        DiagnosticKind::PackageArtifactWriteFailed => MessageTemplate::new(PACKAGE_ARTIFACT_WRITE_FAILED),
        DiagnosticKind::StandardLibraryManifestInvalid => MessageTemplate::new(STANDARD_LIBRARY_MANIFEST_INVALID),
        DiagnosticKind::StandardLibraryArtifactLengthMismatch => {
            MessageTemplate::new(STANDARD_LIBRARY_ARTIFACT_LENGTH_MISMATCH)
        }
        DiagnosticKind::StandardLibraryArtifactDigestMismatch => {
            MessageTemplate::new(STANDARD_LIBRARY_ARTIFACT_DIGEST_MISMATCH)
        }
        DiagnosticKind::StandardLibraryTargetUnavailable => MessageTemplate::new(STANDARD_LIBRARY_TARGET_UNAVAILABLE),
        DiagnosticKind::StandardLibraryRuntimeAbiMismatch => {
            MessageTemplate::new(STANDARD_LIBRARY_RUNTIME_ABI_MISMATCH)
        }
        DiagnosticKind::ToolchainSignatureReadFailed => MessageTemplate::new(TOOLCHAIN_SIGNATURE_READ_FAILED),
        DiagnosticKind::ToolchainSignatureMissing => MessageTemplate::new(TOOLCHAIN_SIGNATURE_MISSING),
        DiagnosticKind::ToolchainSignatureWrong => MessageTemplate::new(TOOLCHAIN_SIGNATURE_WRONG),
        DiagnosticKind::UnofficialStandardLibraryNotAccepted => {
            MessageTemplate::new(UNOFFICIAL_STANDARD_LIBRARY_NOT_ACCEPTED)
        }
        DiagnosticKind::UnofficialToolchainAccepted => MessageTemplate::new(UNOFFICIAL_TOOLCHAIN_ACCEPTED),
        DiagnosticKind::RequestDuplicateSourceInput => MessageTemplate::new(REQUEST_DUPLICATE_SOURCE_INPUT),
        DiagnosticKind::RequestInvalidWorkerBudget => MessageTemplate::new(REQUEST_INVALID_WORKER_BUDGET),
        DiagnosticKind::RequestUnsupportedProductEmission => MessageTemplate::new(REQUEST_UNSUPPORTED_PRODUCT_EMISSION),
        DiagnosticKind::InspectionReportWriteFailed => MessageTemplate::new(INSPECTION_REPORT_WRITE_FAILED),
        DiagnosticKind::CompilerProfileWriteFailed => MessageTemplate::new(COMPILER_PROFILE_WRITE_FAILED),
        DiagnosticKind::RuntimeArtifactMetadataReadFailed => {
            MessageTemplate::new(RUNTIME_ARTIFACT_METADATA_READ_FAILED)
        }
        DiagnosticKind::RuntimeArtifactMetadataInvalid => MessageTemplate::new(RUNTIME_ARTIFACT_METADATA_INVALID),
        DiagnosticKind::RuntimeArtifactTargetMismatch => MessageTemplate::new(RUNTIME_ARTIFACT_TARGET_MISMATCH),
        DiagnosticKind::RuntimeArtifactAbiMismatch => MessageTemplate::new(RUNTIME_ARTIFACT_ABI_MISMATCH),
        DiagnosticKind::ProjectManifestReadFailed => MessageTemplate::new(PROJECT_MANIFEST_READ_FAILED),
        DiagnosticKind::ProjectManifestParseFailed => MessageTemplate::new(PROJECT_MANIFEST_PARSE_FAILED),
        DiagnosticKind::ProjectManifestUnsupportedFormat => MessageTemplate::new(PROJECT_MANIFEST_UNSUPPORTED_FORMAT),
        DiagnosticKind::ProjectManifestInvalidPath => MessageTemplate::new(PROJECT_MANIFEST_INVALID_PATH),
        DiagnosticKind::ProjectManifestInvalidName => MessageTemplate::new(PROJECT_MANIFEST_INVALID_NAME),
        DiagnosticKind::ProjectManifestMissingSelection => MessageTemplate::new(PROJECT_MANIFEST_MISSING_SELECTION),
        DiagnosticKind::ProjectManifestMissingRootPackage => {
            MessageTemplate::new(PROJECT_MANIFEST_MISSING_ROOT_PACKAGE)
        }
        DiagnosticKind::ProjectManifestUndeclaredFeature => MessageTemplate::new(PROJECT_MANIFEST_UNDECLARED_FEATURE),
        DiagnosticKind::ProjectManifestUnneededTrust => MessageTemplate::new(PROJECT_MANIFEST_UNNEEDED_TRUST),
        DiagnosticKind::ProjectManifestUnknownSourceRoot => MessageTemplate::new(PROJECT_MANIFEST_UNKNOWN_SOURCE_ROOT),
        DiagnosticKind::ProjectManifestUnknownTarget => MessageTemplate::new(PROJECT_MANIFEST_UNKNOWN_TARGET),
        DiagnosticKind::ProjectManifestUnknownCpu => MessageTemplate::new(PROJECT_MANIFEST_UNKNOWN_CPU),
        DiagnosticKind::ProjectManifestUnknownTargetPredicateProperty => {
            MessageTemplate::new(PROJECT_MANIFEST_UNKNOWN_TARGET_PREDICATE_PROPERTY)
        }
        DiagnosticKind::ProjectManifestTargetPredicateValueKindMismatch => {
            MessageTemplate::new(PROJECT_MANIFEST_TARGET_PREDICATE_VALUE_KIND_MISMATCH)
        }
        DiagnosticKind::ProjectManifestUnexpectedTestedLibrary => {
            MessageTemplate::new(PROJECT_MANIFEST_UNEXPECTED_TESTED_LIBRARY)
        }
        DiagnosticKind::ProjectPackageVersionInvalid => MessageTemplate::new(PROJECT_PACKAGE_VERSION_INVALID),
        DiagnosticKind::ProjectPackageVersionMissingWorkspace => {
            MessageTemplate::new(PROJECT_PACKAGE_VERSION_MISSING_WORKSPACE)
        }
        DiagnosticKind::ProjectPackageIdentityReserved => MessageTemplate::new(PROJECT_PACKAGE_IDENTITY_RESERVED),
        DiagnosticKind::ProjectStandardLibraryPackageIdentityRequired => {
            MessageTemplate::new(PROJECT_STANDARD_LIBRARY_PACKAGE_IDENTITY_REQUIRED)
        }
        DiagnosticKind::ProjectStandardLibraryRootPackageRequired => {
            MessageTemplate::new(PROJECT_STANDARD_LIBRARY_ROOT_PACKAGE_REQUIRED)
        }
        DiagnosticKind::ProjectManifestDuplicateSelection => MessageTemplate::new(PROJECT_MANIFEST_DUPLICATE_SELECTION),
        DiagnosticKind::ProjectSourceRootInvalid => MessageTemplate::new(PROJECT_SOURCE_ROOT_INVALID),
        DiagnosticKind::ProjectSourceRootReadFailed => MessageTemplate::new(PROJECT_SOURCE_ROOT_READ_FAILED),
        DiagnosticKind::ProjectWorkspacePackagePathReadFailed => {
            MessageTemplate::new(PROJECT_WORKSPACE_PACKAGE_PATH_READ_FAILED)
        }
        DiagnosticKind::ProjectSourceRootContainsSymlink => MessageTemplate::new(PROJECT_SOURCE_ROOT_CONTAINS_SYMLINK),
        DiagnosticKind::ProjectSourceRootContainsNonUtf8Path => {
            MessageTemplate::new(PROJECT_SOURCE_ROOT_CONTAINS_NON_UTF8_PATH)
        }
        DiagnosticKind::ProjectDependencyPackageUnknown => MessageTemplate::new(PROJECT_DEPENDENCY_PACKAGE_UNKNOWN),
        DiagnosticKind::ProjectDependencyProductUnknown => MessageTemplate::new(PROJECT_DEPENDENCY_PRODUCT_UNKNOWN),
        DiagnosticKind::ProjectDependencyProductNotLibrary => {
            MessageTemplate::new(PROJECT_DEPENDENCY_PRODUCT_NOT_LIBRARY)
        }
        DiagnosticKind::ProjectDependencyProductTargetUnavailable => {
            MessageTemplate::new(PROJECT_DEPENDENCY_PRODUCT_TARGET_UNAVAILABLE)
        }
        DiagnosticKind::ProjectDependencyCycle => MessageTemplate::new(PROJECT_DEPENDENCY_CYCLE),
        DiagnosticKind::ProjectCommandSelectionInvalid => MessageTemplate::new(PROJECT_COMMAND_SELECTION_INVALID),
        DiagnosticKind::ProjectGeneratorFailed => MessageTemplate::new(PROJECT_GENERATOR_FAILED),
        DiagnosticKind::ProjectCommandFailed => MessageTemplate::new(PROJECT_COMMAND_FAILED),
        DiagnosticKind::ProjectInitializationIdentityInvalid => {
            MessageTemplate::new(PROJECT_INITIALIZATION_IDENTITY_INVALID)
        }
        DiagnosticKind::ProjectInitializationPathConflict => MessageTemplate::new(PROJECT_INITIALIZATION_PATH_CONFLICT),
        DiagnosticKind::ProjectInitializationWriteFailed => MessageTemplate::new(PROJECT_INITIALIZATION_WRITE_FAILED),
        DiagnosticKind::FormatterSourceNotFormatted => MessageTemplate::new(FORMATTER_SOURCE_NOT_FORMATTED),
        DiagnosticKind::FormatterSourceInvalidUtf8 => MessageTemplate::new(FORMATTER_SOURCE_INVALID_UTF8),
        DiagnosticKind::FormatterSourceTooLarge => MessageTemplate::new(FORMATTER_SOURCE_TOO_LARGE),
        DiagnosticKind::FormatterSourceHasSyntaxErrors => MessageTemplate::new(FORMATTER_SOURCE_HAS_SYNTAX_ERRORS),
        DiagnosticKind::FormatterSourceWriteFailed => MessageTemplate::new(FORMATTER_SOURCE_WRITE_FAILED),
        DiagnosticKind::FormatterConfigurationReadFailed => MessageTemplate::new(FORMATTER_CONFIGURATION_READ_FAILED),
        DiagnosticKind::FormatterConfigurationMalformed => MessageTemplate::new(FORMATTER_CONFIGURATION_MALFORMED),
        DiagnosticKind::FormatterConfigurationUnknownRule => MessageTemplate::new(FORMATTER_CONFIGURATION_UNKNOWN_RULE),
        DiagnosticKind::FormatterConfigurationInvalidMaximumWidth => {
            MessageTemplate::new(FORMATTER_CONFIGURATION_INVALID_MAXIMUM_WIDTH)
        }
        DiagnosticKind::LexicalInvalidCharacter => MessageTemplate::new(LEXICAL_INVALID_CHARACTER),
        DiagnosticKind::LexicalMisplacedBom => MessageTemplate::new(LEXICAL_MISPLACED_BOM),
        DiagnosticKind::LexicalLoneCarriageReturn => MessageTemplate::new(LEXICAL_LONE_CARRIAGE_RETURN),
        DiagnosticKind::LexicalNonAsciiIdentifier => MessageTemplate::new(LEXICAL_NON_ASCII_IDENTIFIER),
        DiagnosticKind::LexicalInvalidIdentifier => MessageTemplate::new(LEXICAL_INVALID_IDENTIFIER),
        DiagnosticKind::LexicalMalformedNumericLiteral => MessageTemplate::new(LEXICAL_MALFORMED_NUMERIC_LITERAL),
        DiagnosticKind::LexicalInvalidNumericSuffix => MessageTemplate::new(LEXICAL_INVALID_NUMERIC_SUFFIX),
        DiagnosticKind::LexicalMalformedCharacterLiteral => MessageTemplate::new(LEXICAL_MALFORMED_CHARACTER_LITERAL),
        DiagnosticKind::LexicalUnterminatedCharacterLiteral => {
            MessageTemplate::new(LEXICAL_UNTERMINATED_CHARACTER_LITERAL)
        }
        DiagnosticKind::LexicalUnterminatedStringLiteral => MessageTemplate::new(LEXICAL_UNTERMINATED_STRING_LITERAL),
        DiagnosticKind::LexicalTextAfterOpeningQuotes => MessageTemplate::new(LEXICAL_TEXT_AFTER_OPENING_QUOTES),
        DiagnosticKind::LexicalTextBeforeClosingQuotes => MessageTemplate::new(LEXICAL_TEXT_BEFORE_CLOSING_QUOTES),
        DiagnosticKind::LexicalMissingStringIndentation => MessageTemplate::new(LEXICAL_MISSING_STRING_INDENTATION),
        DiagnosticKind::LexicalUnescapedTemplateBrace => MessageTemplate::new(LEXICAL_UNESCAPED_TEMPLATE_BRACE),
        DiagnosticKind::LexicalUnknownEscape => MessageTemplate::new(LEXICAL_UNKNOWN_ESCAPE),
        DiagnosticKind::LexicalInvalidUnicodeEscape => MessageTemplate::new(LEXICAL_INVALID_UNICODE_ESCAPE),
        DiagnosticKind::LexicalUnterminatedBlockComment => MessageTemplate::new(LEXICAL_UNTERMINATED_BLOCK_COMMENT),
        DiagnosticKind::LexicalStarAfterTargetSelection => MessageTemplate::new(LEXICAL_STAR_AFTER_TARGET_SELECTION),
        DiagnosticKind::SyntaxExpectedToken => MessageTemplate::new(SYNTAX_EXPECTED_TOKEN),
        DiagnosticKind::SyntaxExpectedExpression => MessageTemplate::new(SYNTAX_EXPECTED_EXPRESSION),
        DiagnosticKind::SyntaxUnexpectedToken => MessageTemplate::new(SYNTAX_UNEXPECTED_TOKEN),
        DiagnosticKind::SyntaxUnexpectedEof => MessageTemplate::new(SYNTAX_UNEXPECTED_EOF),
        DiagnosticKind::SyntaxNestingLimitExceeded => MessageTemplate::new(SYNTAX_NESTING_LIMIT_EXCEEDED),
        DiagnosticKind::SyntaxInvalidDirectiveTarget => MessageTemplate::new(SYNTAX_INVALID_DIRECTIVE_TARGET),
        DiagnosticKind::SyntaxUnknownDirective => MessageTemplate::new(&[
            MessageTemplatePart::Text("there is no directive "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
        ]),
        DiagnosticKind::SyntaxForeignForm => MessageTemplate::new(&[
            MessageTemplatePart::Text("Bray doesn't write this as "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
        ]),
        DiagnosticKind::DeclarationDuplicateName => MessageTemplate::new(DECLARATION_DUPLICATE_NAME),
        DiagnosticKind::DeclarationConflictingModuleVisibility => {
            MessageTemplate::new(DECLARATION_CONFLICTING_MODULE_VISIBILITY)
        }
        DiagnosticKind::DeclarationConflictingModuleTrust => MessageTemplate::new(DECLARATION_CONFLICTING_MODULE_TRUST),
        DiagnosticKind::DeclarationTrustedOutsideTrustedModule => {
            MessageTemplate::new(DECLARATION_TRUSTED_OUTSIDE_TRUSTED_MODULE)
        }
        DiagnosticKind::DeclarationTrustedModuleWithoutTrusted => {
            MessageTemplate::new(DECLARATION_TRUSTED_MODULE_WITHOUT_TRUSTED)
        }
        DiagnosticKind::DeclarationTrustedModuleNotAccepted => {
            MessageTemplate::new(DECLARATION_TRUSTED_MODULE_NOT_ACCEPTED)
        }
        DiagnosticKind::DeclarationInternalUseOutsideTrustedModule => {
            MessageTemplate::new(DECLARATION_INTERNAL_USE_OUTSIDE_TRUSTED_MODULE)
        }
        DiagnosticKind::DeclarationDuplicateModifier => MessageTemplate::new(DECLARATION_DUPLICATE_MODIFIER),
        DiagnosticKind::DeclarationIncompatibleModifiers => MessageTemplate::new(DECLARATION_INCOMPATIBLE_MODIFIERS),
        DiagnosticKind::DeclarationInvalidModifier => MessageTemplate::new(DECLARATION_INVALID_MODIFIER),
        DiagnosticKind::DeclarationBodyRequired => MessageTemplate::new(DECLARATION_BODY_REQUIRED),
        DiagnosticKind::DeclarationBodyNotAllowed => MessageTemplate::new(DECLARATION_BODY_NOT_ALLOWED),
        DiagnosticKind::DeclarationDuplicateDirective => MessageTemplate::new(DECLARATION_DUPLICATE_DIRECTIVE),
        DiagnosticKind::DeclarationIncompatibleDirectives => MessageTemplate::new(DECLARATION_INCOMPATIBLE_DIRECTIVES),
        DiagnosticKind::DeclarationInvalidDirectiveTarget => MessageTemplate::new(DECLARATION_INVALID_DIRECTIVE_TARGET),
        DiagnosticKind::DeclarationInvalidParameterOrder => MessageTemplate::new(DECLARATION_INVALID_PARAMETER_ORDER),
        DiagnosticKind::DeclarationInvalidMemberPlacement => MessageTemplate::new(DECLARATION_INVALID_MEMBER_PLACEMENT),
        DiagnosticKind::DeclarationConditionalEnd => MessageTemplate::new(&[MessageTemplatePart::Text(
            "an implementation with a `with` clause can't declare `destruct` or `finalize`",
        )]),
        DiagnosticKind::DeclarationDuplicateLifecycleSlot => MessageTemplate::new(DECLARATION_DUPLICATE_LIFECYCLE_SLOT),
        DiagnosticKind::BindingUnresolvedName => MessageTemplate::new(BINDING_UNRESOLVED_NAME),
        DiagnosticKind::BindingRuntimeValueInConstant => MessageTemplate::new(BINDING_RUNTIME_VALUE_IN_CONSTANT),
        DiagnosticKind::BindingEnclosingValueInLambda => MessageTemplate::new(BINDING_ENCLOSING_VALUE_IN_LAMBDA),
        DiagnosticKind::BindingAmbiguousName => MessageTemplate::new(BINDING_AMBIGUOUS_NAME),
        DiagnosticKind::BindingInaccessibleName => MessageTemplate::new(BINDING_INACCESSIBLE_NAME),
        DiagnosticKind::BindingUndeclaredDependency => MessageTemplate::new(BINDING_UNDECLARED_DEPENDENCY),
        DiagnosticKind::BindingUnusedUsing => MessageTemplate::new(BINDING_UNUSED_USING),
        DiagnosticKind::BindingUnreadVariable => MessageTemplate::new(BINDING_UNREAD_VARIABLE),
        DiagnosticKind::BindingWrongNameKind => MessageTemplate::new(BINDING_WRONG_NAME_KIND),
        DiagnosticKind::BindingNameAlreadyDefined => MessageTemplate::new(BINDING_NAME_ALREADY_DEFINED),
        DiagnosticKind::BindingIncoherentAlternativePattern => {
            MessageTemplate::new(BINDING_INCOHERENT_ALTERNATIVE_PATTERN)
        }
        DiagnosticKind::CheckingIncompatibleExpressionType => {
            MessageTemplate::new(CHECKING_INCOMPATIBLE_EXPRESSION_TYPE)
        }
        DiagnosticKind::CheckingDifferentValueTypes => MessageTemplate::new(CHECKING_DIFFERENT_VALUE_TYPES),
        DiagnosticKind::CheckingMissingViewImplementation => MessageTemplate::new(CHECKING_MISSING_VIEW_IMPLEMENTATION),
        DiagnosticKind::CheckingUniterableSource => MessageTemplate::new(CHECKING_UNITERABLE_SOURCE),
        DiagnosticKind::CheckingTypeLacksTrait => MessageTemplate::new(CHECKING_TYPE_LACKS_TRAIT),
        DiagnosticKind::CheckingUnmetViewRefinement => MessageTemplate::new(CHECKING_UNMET_VIEW_REFINEMENT),
        DiagnosticKind::CheckingImplementationNotImported => MessageTemplate::new(CHECKING_IMPLEMENTATION_NOT_IMPORTED),
        DiagnosticKind::CheckingForeignInherentImplementation => {
            MessageTemplate::new(CHECKING_FOREIGN_INHERENT_IMPLEMENTATION)
        }
        DiagnosticKind::CheckingUndeterminedImplementationParameter => {
            MessageTemplate::new(CHECKING_UNDETERMINED_IMPLEMENTATION_PARAMETER)
        }
        DiagnosticKind::CheckingInvalidConstructorResult => MessageTemplate::new(CHECKING_INVALID_CONSTRUCTOR_RESULT),
        DiagnosticKind::CheckingUndecidedGenericArgument => MessageTemplate::new(CHECKING_UNDECIDED_GENERIC_ARGUMENT),
        DiagnosticKind::CheckingCapacityExceeded => MessageTemplate::new(CHECKING_CAPACITY_EXCEEDED),
        DiagnosticKind::CheckingIncompatiblePattern => MessageTemplate::new(CHECKING_INCOMPATIBLE_PATTERN),
        DiagnosticKind::CheckingRefutablePattern => MessageTemplate::new(CHECKING_REFUTABLE_PATTERN),
        DiagnosticKind::CheckingBindingInPatternTest => MessageTemplate::new(CHECKING_BINDING_IN_PATTERN_TEST),
        DiagnosticKind::CheckingNonExhaustiveMatch => MessageTemplate::new(CHECKING_NON_EXHAUSTIVE_MATCH),
        DiagnosticKind::CheckingUnreachableMatchArm => MessageTemplate::new(CHECKING_UNREACHABLE_MATCH_ARM),
        DiagnosticKind::CheckingUnreachablePatternAlternative => {
            MessageTemplate::new(CHECKING_UNREACHABLE_PATTERN_ALTERNATIVE)
        }
        DiagnosticKind::CheckingUnreadStore => MessageTemplate::new(CHECKING_UNREAD_STORE),
        DiagnosticKind::CheckingIgnoredExpressionResult => MessageTemplate::new(&[
            MessageTemplatePart::Text("standalone expression result of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" is ignored"),
        ]),
        DiagnosticKind::CheckingCannotInferExpressionType => {
            MessageTemplate::new(CHECKING_CANNOT_INFER_EXPRESSION_TYPE)
        }
        DiagnosticKind::CheckingTypeNotConstructible => MessageTemplate::new(&[
            MessageTemplatePart::Text("a value of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" cannot be constructed from fields"),
        ]),
        DiagnosticKind::CheckingRangeElementTypeMustBeInteger => {
            MessageTemplate::new(CHECKING_RANGE_ELEMENT_TYPE_MUST_BE_INTEGER)
        }
        DiagnosticKind::CheckingTraitConstraintUnsatisfied => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" doesn't meet the with clause of "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
        ]),
        DiagnosticKind::CheckingTypeConditionNotSatisfied => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" doesn't satisfy "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
        ]),
        DiagnosticKind::CheckingTypeConditionFieldNotSatisfied => MessageTemplate::new(&[
            MessageTemplatePart::Text("this type doesn't satisfy "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(", because field "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" has type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingMutuallyBorrowingOwners => MessageTemplate::new(&[MessageTemplatePart::Text(
            "these two values hold borrows of each other, so neither can end before the other",
        )]),
        DiagnosticKind::CheckingValueKeptAcrossAwait => MessageTemplate::new(&[
            MessageTemplatePart::Text("a value of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" can't move to another thread, but this body keeps it across an `await`"),
        ]),
        DiagnosticKind::CheckingThreadBorrowKeptAcrossAwait => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this body keeps a borrow of a thread-local static across an `await`, but it can continue on another thread",
        )]),
        DiagnosticKind::CheckingUnendingFiniteIterator => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this cursor implements `FiniteIterator`, but it can give elements forever",
        )]),
        DiagnosticKind::CheckingInexactRemainingCount => MessageTemplate::new(&[MessageTemplatePart::Text(
            "`next` of this cursor doesn't follow the number of elements that `remaining` returns",
        )]),
        DiagnosticKind::CheckingFiniteIteratorWithoutIterator => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" implements `FiniteIterator` but not `Iterator`"),
        ]),
        DiagnosticKind::CheckingIterableCursorNotIterator => MessageTemplate::new(&[
            MessageTemplatePart::Text("the `Cursor` of this `Iterable` implementation is "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(", which doesn't implement `Iterator`"),
        ]),
        DiagnosticKind::CheckingIterableElementMismatch => MessageTemplate::new(&[
            MessageTemplatePart::Text("this `Iterable` implementation declares elements of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
            MessageTemplatePart::Text(", but its cursor gives elements of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingFoldElementNotBool => MessageTemplate::new(&[
            MessageTemplatePart::Text("`all` and `any` need `bool` elements, but this source gives "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingFoldCursorNotFinite => MessageTemplate::new(&[
            MessageTemplatePart::Text("`all` and `any` need a cursor that implements `FiniteIterator`, but "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" doesn't"),
        ]),
        DiagnosticKind::CheckingMisalignedPackedBorrow => MessageTemplate::new(&[
            MessageTemplatePart::Text("cannot borrow this "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(", because its packed layout does not guarantee the alignment of the type"),
        ]),
        DiagnosticKind::CheckingUnnamedStaticInResult => MessageTemplate::new(&[
            MessageTemplatePart::Text("code can change the static "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" through this result, but the declaration doesn't name it"),
        ]),
        DiagnosticKind::CheckingUnnamedExternalInResult => MessageTemplate::new(&[MessageTemplatePart::Text(
            "code can change storage outside the program through this result, but the declaration doesn't name `external`",
        )]),
        DiagnosticKind::CheckingStoredExternalBorrow => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this stores a borrow in an input through which code can change storage outside the program",
        )]),
        DiagnosticKind::CheckingInputBorrowStoredOutside => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this stores a borrow from an input outside the program",
        )]),
        DiagnosticKind::CheckingStoredStaticBorrow => MessageTemplate::new(&[
            MessageTemplatePart::Text("this stores a borrow in an input through which code can change the static "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
        ]),
        DiagnosticKind::CheckingCallRequired => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" can't be used as a value, only called"),
        ]),
        DiagnosticKind::CheckingDefaultChangesArgument => MessageTemplate::new(&[
            MessageTemplatePart::Text("a default value can't change this argument of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(", or borrow it in a way that lets it change"),
        ]),
        DiagnosticKind::CheckingRefinementImplemented => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a trait refinement can't be implemented",
        )]),
        DiagnosticKind::CheckingRefinementConstrainsSelf => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a trait refinement can't constrain `Self`",
        )]),
        DiagnosticKind::CheckingRefinementOfRefinement => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a trait refinement can only refine a trait, not another refinement",
        )]),
        DiagnosticKind::CheckingCopyContractImplemented => {
            MessageTemplate::new(&[MessageTemplatePart::Text("`Copyable` can't be implemented")])
        }
        DiagnosticKind::CheckingTraitNotFromParts => MessageTemplate::new(&[
            MessageTemplatePart::Text("a type can't get "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" from its parts"),
        ]),
        DiagnosticKind::CheckingPartsImplementationSubject => MessageTemplate::new(&[
            MessageTemplatePart::Text("an implementation with `@parts` can't be for only the type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingPartLeavesLoop => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a part of a value leaves its loop",
        )]),
        DiagnosticKind::CheckingRepeatedPartsTrait => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" repeats an implementation that this directive already gives the type"),
        ]),
        DiagnosticKind::CheckingPartLacksTrait => MessageTemplate::new(&[
            MessageTemplatePart::Text("a part of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" doesn't implement "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
        ]),
        DiagnosticKind::CheckingHiddenParts => MessageTemplate::new(&[
            MessageTemplatePart::Text("a type without a body, with a packed layout or without a stored tag can't get "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" from its parts"),
        ]),
        DiagnosticKind::CheckingBorrowsEntryMutableThroughShared => MessageTemplate::new(&[
            MessageTemplatePart::Text("this entry borrows "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" mutably, but the call is lent it only shared"),
        ]),
        DiagnosticKind::CheckingBorrowsEntryOwnedInput => MessageTemplate::new(&[
            MessageTemplatePart::Text("the call owns "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(", so its result can't keep a borrow of it"),
        ]),
        DiagnosticKind::CheckingGrowingImplementationSearch => MessageTemplate::new(&[
            MessageTemplatePart::Text("can't show that "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" implements "),
            MessageTemplatePart::Arg(DiagnosticArgName::InterfaceSymbolIdentity),
            MessageTemplatePart::Text(", because the implementation needs itself for ever larger types"),
        ]),
        DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" doesn't meet the with clause of its type"),
        ]),
        DiagnosticKind::CheckingNoCompatiblePropagationBoundary => {
            MessageTemplate::new(CHECKING_NO_COMPATIBLE_PROPAGATION_BOUNDARY)
        }
        DiagnosticKind::CheckingNoConversion => MessageTemplate::new(&[
            MessageTemplatePart::Text("`as` can't convert "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" to "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
        ]),
        DiagnosticKind::CheckingTriedValueNotResult => MessageTemplate::new(&[
            MessageTemplatePart::Text("`try` needs a `Result` or a `RunResult`, but found "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingPropagatedValueNotNullable => MessageTemplate::new(&[
            MessageTemplatePart::Text("`?` needs a nullable value, but found "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingInvalidConstantExpression => MessageTemplate::new(CHECKING_INVALID_CONSTANT_EXPRESSION),
        DiagnosticKind::CheckingNonMaterializableConstant => MessageTemplate::new(CHECKING_NON_MATERIALIZABLE_CONSTANT),
        DiagnosticKind::CheckingInvalidConstantOperation => MessageTemplate::new(CHECKING_INVALID_CONSTANT_OPERATION),
        DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable => {
            MessageTemplate::new(CHECKING_ARRAY_GENERATOR_CARDINALITY_NOT_PROVABLE)
        }
        DiagnosticKind::CheckingPartValueNotProvable => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this construction might not get exactly one value for each part",
        )]),
        DiagnosticKind::CheckingInvalidStoredType => MessageTemplate::new(CHECKING_INVALID_STORED_TYPE),
        DiagnosticKind::CheckingRecursiveTypeRepresentation => {
            MessageTemplate::new(CHECKING_RECURSIVE_TYPE_REPRESENTATION)
        }
        DiagnosticKind::CheckingRecursiveCondition => MessageTemplate::new(&[
            MessageTemplatePart::Text("a condition of "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(" depends on itself"),
        ]),
        DiagnosticKind::CheckingInapplicableMember => MessageTemplate::new(&[
            MessageTemplatePart::Text("member "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" isn't available for "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingGrowingType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this type contains ever larger versions of itself",
        )]),
        DiagnosticKind::CheckingSelfTakingTotalFunction => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a type can't contain a `total` function value that takes the same type",
        )]),
        DiagnosticKind::CheckingSelfOwningType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a type can't own itself through a shared owner whose content can change",
        )]),
        DiagnosticKind::CheckingEndlessType => MessageTemplate::new(&[
            MessageTemplatePart::Text("the parts of "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" never end, because they contain ever larger versions of the same type"),
        ]),
        DiagnosticKind::CheckingInvalidLayoutDirective => MessageTemplate::new(CHECKING_INVALID_LAYOUT_DIRECTIVE),
        DiagnosticKind::CheckingInvalidCopyContract => MessageTemplate::new(CHECKING_INVALID_COPY_CONTRACT),
        DiagnosticKind::CheckingRepeatedArrayElementNotCopyable => MessageTemplate::new(&[
            MessageTemplatePart::Text("repeated-array syntax requires a copyable element type, but "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" has no copy contract"),
        ]),
        DiagnosticKind::CheckingInvalidUnionTag => MessageTemplate::new(CHECKING_INVALID_UNION_TAG),
        DiagnosticKind::CheckingUseOfMovedStorage => MessageTemplate::new(CHECKING_USE_OF_MOVED_STORAGE),
        DiagnosticKind::CheckingDestructorOwnershipIntroduction => MessageTemplate::new(&[
            MessageTemplatePart::Text("this operation may install a value of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(
                " through the destructor receiver, introducing graceful cleanup after destruction has begun",
            ),
        ]),
        DiagnosticKind::CheckingUnprovedDestructorEffects => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this operation may change the destructor receiver or its dependencies without preserving terminal ownership on every outcome",
        )]),
        DiagnosticKind::CheckingIncompleteLifecycleStorage => {
            MessageTemplate::new(CHECKING_INCOMPLETE_LIFECYCLE_STORAGE)
        }
        DiagnosticKind::CheckingConflictingBorrow => MessageTemplate::new(CHECKING_CONFLICTING_BORROW),
        DiagnosticKind::CheckingMissingMutationAuthority => MessageTemplate::new(CHECKING_MISSING_MUTATION_AUTHORITY),
        DiagnosticKind::CheckingMissingStorageOwnership => MessageTemplate::new(CHECKING_MISSING_STORAGE_OWNERSHIP),
        DiagnosticKind::CheckingUnsizedValue => MessageTemplate::new(CHECKING_UNSIZED_VALUE),
        DiagnosticKind::CheckingAbsentValueWithoutNullableType => {
            MessageTemplate::new(CHECKING_ABSENT_VALUE_WITHOUT_NULLABLE_TYPE)
        }
        DiagnosticKind::CheckingInactiveUnionPayload => MessageTemplate::new(CHECKING_INACTIVE_UNION_PAYLOAD),
        DiagnosticKind::CheckingAbsentNullableValue => MessageTemplate::new(CHECKING_ABSENT_NULLABLE_VALUE),
        DiagnosticKind::CheckingEscapingStorageDependency => MessageTemplate::new(CHECKING_ESCAPING_STORAGE_DEPENDENCY),
        DiagnosticKind::CheckingUndeclaredResultBorrow => MessageTemplate::new(CHECKING_UNDECLARED_RESULT_BORROW),
        DiagnosticKind::CheckingStoredLentBorrow => MessageTemplate::new(CHECKING_STORED_LENT_BORROW),
        DiagnosticKind::CheckingCircularBorrow => MessageTemplate::new(CHECKING_CIRCULAR_BORROW),
        DiagnosticKind::CheckingBorrowedPartEndsFirst => MessageTemplate::new(CHECKING_BORROWED_PART_ENDS_FIRST),
        DiagnosticKind::CheckingHiddenBorrowStore => MessageTemplate::new(CHECKING_HIDDEN_BORROW_STORE),
        DiagnosticKind::CheckingHiddenCallableStore => MessageTemplate::new(CHECKING_HIDDEN_CALLABLE_STORE),
        DiagnosticKind::CheckingUnrestoredRawMove => MessageTemplate::new(CHECKING_UNRESTORED_RAW_MOVE),
        DiagnosticKind::CheckingMissingTrustBoundary => MessageTemplate::new(CHECKING_MISSING_TRUST_BOUNDARY),
        DiagnosticKind::CheckingRedundantTrustBoundary => MessageTemplate::new(CHECKING_REDUNDANT_TRUST_BOUNDARY),
        DiagnosticKind::CheckingIsolationNotProven => MessageTemplate::new(CHECKING_ISOLATION_NOT_PROVEN),
        DiagnosticKind::CheckingIsolationPromiseNotProven => {
            MessageTemplate::new(CHECKING_ISOLATION_PROMISE_NOT_PROVEN)
        }
        DiagnosticKind::CheckingBrokenIsolation => MessageTemplate::new(CHECKING_BROKEN_ISOLATION),
        DiagnosticKind::CheckingMisplacedTrustedIsolation => MessageTemplate::new(CHECKING_MISPLACED_TRUSTED_ISOLATION),
        DiagnosticKind::CheckingMissingTraitFulfillment => MessageTemplate::new(CHECKING_MISSING_TRAIT_FULFILLMENT),
        DiagnosticKind::CheckingExtraTraitFulfillment => MessageTemplate::new(CHECKING_EXTRA_TRAIT_FULFILLMENT),
        DiagnosticKind::CheckingIncompatibleTraitFulfillment => {
            MessageTemplate::new(CHECKING_INCOMPATIBLE_TRAIT_FULFILLMENT)
        }
        DiagnosticKind::CheckingDuplicateTraitFulfillment => MessageTemplate::new(CHECKING_DUPLICATE_TRAIT_FULFILLMENT),
        DiagnosticKind::CheckingOverlappingImplementation => MessageTemplate::new(CHECKING_OVERLAPPING_IMPLEMENTATION),
        DiagnosticKind::CheckingUngroupedImplementationOverloads => {
            MessageTemplate::new(CHECKING_UNGROUPED_IMPLEMENTATION_OVERLOADS)
        }
        DiagnosticKind::CheckingInvalidImplementationOverloadHeader => {
            MessageTemplate::new(CHECKING_INVALID_IMPLEMENTATION_OVERLOAD_HEADER)
        }
        DiagnosticKind::CheckingInvalidImplementationOverloadArm => {
            MessageTemplate::new(CHECKING_INVALID_IMPLEMENTATION_OVERLOAD_ARM)
        }
        DiagnosticKind::CheckingDuplicateImplementationOverloadArm => {
            MessageTemplate::new(CHECKING_DUPLICATE_IMPLEMENTATION_OVERLOAD_ARM)
        }
        DiagnosticKind::CheckingInvalidCallableOverloadArm => {
            MessageTemplate::new(CHECKING_INVALID_CALLABLE_OVERLOAD_ARM)
        }
        DiagnosticKind::CheckingDuplicateCallableOverloadArm => {
            MessageTemplate::new(CHECKING_DUPLICATE_CALLABLE_OVERLOAD_ARM)
        }
        DiagnosticKind::CheckingConflictingCallableOverloadFamily => {
            MessageTemplate::new(CHECKING_CONFLICTING_CALLABLE_OVERLOAD_FAMILY)
        }
        DiagnosticKind::CheckingConflictingCallableOverloadSignature => {
            MessageTemplate::new(CHECKING_CONFLICTING_CALLABLE_OVERLOAD_SIGNATURE)
        }
        DiagnosticKind::CheckingMissingForeignCallableDirective => {
            MessageTemplate::new(CHECKING_MISSING_FOREIGN_CALLABLE_DIRECTIVE)
        }
        DiagnosticKind::CheckingForeignCallableRequiresTrusted => {
            MessageTemplate::new(CHECKING_FOREIGN_CALLABLE_REQUIRES_TRUSTED)
        }
        DiagnosticKind::CheckingForeignCallableRequiresCapability => {
            MessageTemplate::new(CHECKING_FOREIGN_CALLABLE_REQUIRES_CAPABILITY)
        }
        DiagnosticKind::CheckingForeignCallableExecutionUnsupported => {
            MessageTemplate::new(CHECKING_FOREIGN_CALLABLE_EXECUTION_UNSUPPORTED)
        }
        DiagnosticKind::CheckingVariadicCallableContractUnsupported => {
            MessageTemplate::new(CHECKING_VARIADIC_CALLABLE_CONTRACT_UNSUPPORTED)
        }
        DiagnosticKind::CheckingUnknownExecutionProperty => MessageTemplate::new(&[
            MessageTemplatePart::Text("unknown execution property "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
        ]),
        DiagnosticKind::CheckingAccessPathClauseUnsupported => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" is not supported here yet"),
        ]),
        DiagnosticKind::CheckingExecutionGuaranteeNotProven => MessageTemplate::new(&[
            MessageTemplatePart::Text("this code cannot establish its "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" execution guarantee"),
        ]),
        DiagnosticKind::CheckingScopedExitErrorLost => MessageTemplate::new(&[
            MessageTemplatePart::Text("this leaves the body of a `with` successfully, although the end of "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" can return an error"),
        ]),
        DiagnosticKind::CheckingUnresolvedFinalization => MessageTemplate::new(&[
            MessageTemplatePart::Text("ownership of "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" ends while its finalization can still return an error"),
        ]),
        DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable => MessageTemplate::new(&[
            MessageTemplatePart::Text("finalization of "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" requires asynchronous execution in a synchronous scope"),
        ]),
        DiagnosticKind::CheckingElseBodyRequired => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this expression has a value but no else body, and it can end without a value",
        )]),
        DiagnosticKind::CheckingTrustedPredicateNotMarked => MessageTemplate::new(&[
            MessageTemplatePart::Text("trusted predicate "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(" needs `trusted` in front of it in a contract"),
        ]),
        DiagnosticKind::CheckingTypeRequiresFalsePredicate => MessageTemplate::new(&[
            MessageTemplatePart::Text("a type or a trait can only require that trusted predicate "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(" is true, not that it is false"),
        ]),
        DiagnosticKind::CheckingTargetSelectionNeedsIndirection => MessageTemplate::new(&[
            MessageTemplatePart::Text("`.*` doesn't apply to a value of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticKind::CheckingCallableResultRequired => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(" can reach the end of its body without returning "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
        ]),
        DiagnosticKind::CheckingCallableAddressTypeUnsupported => {
            MessageTemplate::new(CHECKING_CALLABLE_ADDRESS_TYPE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingFixedLayoutQueryTypeUnsupported => {
            MessageTemplate::new(CHECKING_FIXED_LAYOUT_QUERY_TYPE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingTrailingLayoutQueryTypeUnsupported => {
            MessageTemplate::new(CHECKING_TRAILING_LAYOUT_QUERY_TYPE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingTypeLayoutOverflow => MessageTemplate::new(&[
            MessageTemplatePart::Text("the storage size of "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" exceeds the addressable range of target "),
            MessageTemplatePart::Arg(DiagnosticArgName::TargetTriple),
        ]),
        DiagnosticKind::CheckingMemoryPointeeTypeUnsupported => {
            MessageTemplate::new(CHECKING_MEMORY_POINTEE_TYPE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingTaglessUnionPatternRequiresVariant => {
            MessageTemplate::new(CHECKING_TAGLESS_UNION_PATTERN_REQUIRES_VARIANT)
        }
        DiagnosticKind::CheckingForeignAbiTypeUnsupported => {
            MessageTemplate::new(CHECKING_FOREIGN_ABI_TYPE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingPlatformServiceSignatureMismatch => {
            MessageTemplate::new(CHECKING_PLATFORM_SERVICE_SIGNATURE_MISMATCH)
        }
        DiagnosticKind::CheckingInvalidNativeLinkDirective => {
            MessageTemplate::new(CHECKING_INVALID_NATIVE_LINK_DIRECTIVE)
        }
        DiagnosticKind::CheckingInvalidNativeSymbolDirective => {
            MessageTemplate::new(CHECKING_INVALID_NATIVE_SYMBOL_DIRECTIVE)
        }
        DiagnosticKind::CheckingDuplicateNativeSymbol => MessageTemplate::new(CHECKING_DUPLICATE_NATIVE_SYMBOL),
        DiagnosticKind::CheckingUnavailableNativeLinkInput => {
            MessageTemplate::new(CHECKING_UNAVAILABLE_NATIVE_LINK_INPUT)
        }
        DiagnosticKind::CheckingUndeclaredTrustedCapability => {
            MessageTemplate::new(CHECKING_UNDECLARED_TRUSTED_CAPABILITY)
        }
        DiagnosticKind::CheckingUnusedTrustedCapability => MessageTemplate::new(CHECKING_UNUSED_TRUSTED_CAPABILITY),
        DiagnosticKind::CheckingTrustedCapabilityRequiresTrustedCallable => {
            MessageTemplate::new(CHECKING_TRUSTED_CAPABILITY_REQUIRES_TRUSTED_CALLABLE)
        }
        DiagnosticKind::CheckingAwaitOutsideAsyncCallable => {
            MessageTemplate::new(CHECKING_AWAIT_OUTSIDE_ASYNC_CALLABLE)
        }
        DiagnosticKind::CheckingTaskStartOutsideAsyncCallable => {
            MessageTemplate::new(CHECKING_TASK_START_OUTSIDE_ASYNC_CALLABLE)
        }
        DiagnosticKind::CheckingEntrypointNotAllowed => MessageTemplate::new(CHECKING_ENTRYPOINT_NOT_ALLOWED),
        DiagnosticKind::CheckingMissingEntrypoint => MessageTemplate::new(CHECKING_MISSING_ENTRYPOINT),
        DiagnosticKind::CheckingDuplicateEntrypoint => MessageTemplate::new(CHECKING_DUPLICATE_ENTRYPOINT),
        DiagnosticKind::CheckingEntryCannotBeGeneric => MessageTemplate::new(CHECKING_ENTRY_CANNOT_BE_GENERIC),
        DiagnosticKind::CheckingEntryCannotTakeParameters => {
            MessageTemplate::new(CHECKING_ENTRY_CANNOT_TAKE_PARAMETERS)
        }
        DiagnosticKind::CheckingInvalidEntrypointResult => MessageTemplate::new(CHECKING_INVALID_ENTRYPOINT_RESULT),
        DiagnosticKind::CheckingInvalidTestResult => MessageTemplate::new(CHECKING_INVALID_TEST_RESULT),
        DiagnosticKind::CheckingInvalidTestEntryDirective => {
            MessageTemplate::new(CHECKING_INVALID_TEST_ENTRY_DIRECTIVE)
        }
        DiagnosticKind::CheckingInvalidTestModuleDirective => {
            MessageTemplate::new(CHECKING_INVALID_TEST_MODULE_DIRECTIVE)
        }
        DiagnosticKind::CheckingDuplicateTestIdentity => MessageTemplate::new(CHECKING_DUPLICATE_TEST_IDENTITY),
        DiagnosticKind::CheckingEntryCannotBeConstant => MessageTemplate::new(CHECKING_ENTRY_CANNOT_BE_CONSTANT),
        DiagnosticKind::CheckingEntryCannotRequireTrust => MessageTemplate::new(CHECKING_ENTRY_CANNOT_REQUIRE_TRUST),
        DiagnosticKind::CheckingExportDependsOnInternalDeclaration => {
            MessageTemplate::new(CHECKING_EXPORT_DEPENDS_ON_INTERNAL_DECLARATION)
        }
        DiagnosticKind::CheckingConstantLiteralNotRepresentable => {
            MessageTemplate::new(CHECKING_CONSTANT_LITERAL_NOT_REPRESENTABLE)
        }
        DiagnosticKind::CheckingConstantEvaluationStepLimitExceeded => {
            MessageTemplate::new(CHECKING_CONSTANT_EVALUATION_STEP_LIMIT_EXCEEDED)
        }
        DiagnosticKind::CheckingConstantCallDepthLimitExceeded => {
            MessageTemplate::new(CHECKING_CONSTANT_CALL_DEPTH_LIMIT_EXCEEDED)
        }
        DiagnosticKind::CheckingConstantIntegerSizeLimitExceeded => {
            MessageTemplate::new(CHECKING_CONSTANT_INTEGER_SIZE_LIMIT_EXCEEDED)
        }
        DiagnosticKind::CheckingCyclicConstantDefinition => MessageTemplate::new(CHECKING_CYCLIC_CONSTANT_DEFINITION),
        DiagnosticKind::CheckingConstantEvaluationPanics => MessageTemplate::new(CHECKING_CONSTANT_EVALUATION_PANICS),
        DiagnosticKind::CheckingConstantDivisionByZero => MessageTemplate::new(CHECKING_CONSTANT_DIVISION_BY_ZERO),
        DiagnosticKind::CheckingConstantValueNotRepresentable => {
            MessageTemplate::new(CHECKING_CONSTANT_VALUE_NOT_REPRESENTABLE)
        }
        DiagnosticKind::CheckingNoApplicableCandidate => MessageTemplate::new(CHECKING_NO_APPLICABLE_CANDIDATE),
        DiagnosticKind::CheckingMutableIndexContractRequired => {
            MessageTemplate::new(CHECKING_MUTABLE_INDEX_CONTRACT_REQUIRED)
        }
        DiagnosticKind::CheckingUnknownUnionVariant => MessageTemplate::new(CHECKING_UNKNOWN_UNION_VARIANT),
        DiagnosticKind::CheckingAmbiguousCandidate => MessageTemplate::new(CHECKING_AMBIGUOUS_CANDIDATE),
        DiagnosticKind::CheckingIncompatibleCandidate => MessageTemplate::new(CHECKING_INCOMPATIBLE_CANDIDATE),
        DiagnosticKind::CheckingUnnamedArgument => MessageTemplate::new(CHECKING_UNNAMED_ARGUMENT),
        DiagnosticKind::CheckingMissingInput => MessageTemplate::new(CHECKING_MISSING_INPUT),
        DiagnosticKind::CheckingUnknownInput => MessageTemplate::new(CHECKING_UNKNOWN_INPUT),
        DiagnosticKind::CheckingNoUnnamedConstructor => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this type has no constructor without a name",
        )]),
        DiagnosticKind::CheckingUncallableValue => MessageTemplate::new(&[
            MessageTemplatePart::Text("a value of type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" can't be called"),
        ]),
        DiagnosticKind::CheckingTargetRepresentationUnavailable => {
            MessageTemplate::new(CHECKING_TARGET_REPRESENTATION_UNAVAILABLE)
        }
        DiagnosticKind::CheckingTargetCallableAbiUnavailable => {
            MessageTemplate::new(CHECKING_TARGET_CALLABLE_ABI_UNAVAILABLE)
        }
        DiagnosticKind::CheckingTargetAlignmentUnsupported => {
            MessageTemplate::new(CHECKING_TARGET_ALIGNMENT_UNSUPPORTED)
        }
        DiagnosticKind::CheckingTargetAbiRepresentationUnsupported => {
            MessageTemplate::new(CHECKING_TARGET_ABI_REPRESENTATION_UNSUPPORTED)
        }
        DiagnosticKind::CheckingTargetMemoryOperationUnavailable => {
            MessageTemplate::new(CHECKING_TARGET_MEMORY_OPERATION_UNAVAILABLE)
        }
        DiagnosticKind::CheckingThreadLocalStaticUnavailable => {
            MessageTemplate::new(CHECKING_THREAD_LOCAL_STATIC_UNAVAILABLE)
        }
        DiagnosticKind::CheckingStaticDependencyOutlivesOwner => {
            MessageTemplate::new(CHECKING_STATIC_DEPENDENCY_OUTLIVES_OWNER)
        }
        DiagnosticKind::CheckingStaticLifecycleCycle => MessageTemplate::new(CHECKING_STATIC_LIFECYCLE_CYCLE),
        DiagnosticKind::CheckingStaticSpecializationDivergence => {
            MessageTemplate::new(CHECKING_STATIC_SPECIALIZATION_DIVERGENCE)
        }
        DiagnosticKind::CheckingStaticConstraintUnsatisfied => {
            MessageTemplate::new(CHECKING_STATIC_CONSTRAINT_UNSATISFIED)
        }
        DiagnosticKind::CheckingExternStaticSurfaceUnsupported => {
            MessageTemplate::new(CHECKING_EXTERN_STATIC_SURFACE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingExportedStaticSurfaceUnsupported => {
            MessageTemplate::new(CHECKING_EXPORTED_STATIC_SURFACE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingThreadLocalStaticMainThreadType => {
            MessageTemplate::new(CHECKING_THREAD_LOCAL_STATIC_MAIN_THREAD_TYPE)
        }
        DiagnosticKind::CheckingNativeStaticTypeUnsupported => {
            MessageTemplate::new(CHECKING_NATIVE_STATIC_TYPE_UNSUPPORTED)
        }
        DiagnosticKind::CheckingInvalidTargetControlContract => {
            MessageTemplate::new(CHECKING_INVALID_TARGET_CONTROL_CONTRACT)
        }
        DiagnosticKind::CheckingTargetControlUnsupported => MessageTemplate::new(CHECKING_TARGET_CONTROL_UNSUPPORTED),
        DiagnosticKind::CheckingInvalidAtomicMemoryOrder => MessageTemplate::new(CHECKING_INVALID_ATOMIC_MEMORY_ORDER),
        DiagnosticKind::CheckingInvalidCallbackStateContext => {
            MessageTemplate::new(CHECKING_INVALID_CALLBACK_STATE_CONTEXT)
        }
        DiagnosticKind::CheckingTrustedWitnessTransferNotProven => {
            MessageTemplate::new(&[MessageTemplatePart::Arg(DiagnosticArgName::WitnessTransfer)])
        }
        DiagnosticKind::CheckingConstantCallRequirementNotProven => MessageTemplate::new(&[
            MessageTemplatePart::Text("this "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpressionCategory),
            MessageTemplatePart::Text(" has constant arguments that do not establish its requires clauses"),
        ]),
        DiagnosticKind::CheckingExecutionRequirementNotProven => MessageTemplate::new(&[
            MessageTemplatePart::Text("cannot establish "),
            MessageTemplatePart::Arg(DiagnosticArgName::ContractObligation),
        ]),
        DiagnosticKind::CheckingPredicateBlockNotAllowed => MessageTemplate::new(&[
            MessageTemplatePart::Text("predicate expressions cannot contain a "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
        ]),
        DiagnosticKind::CheckingPostconditionChangedOwnedInput => MessageTemplate::new(&[
            MessageTemplatePart::Text("a postcondition cannot mention owned parameter "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" because the body "),
            MessageTemplatePart::Arg(DiagnosticArgName::OwnedInputChange),
            MessageTemplatePart::Text(" it"),
        ]),
        DiagnosticKind::CheckingContractAssertionMessageNotLiteral => {
            MessageTemplate::new(&[MessageTemplatePart::Text(
                "the message of a contract assertion must be a string literal or none",
            )])
        }
        DiagnosticKind::CheckingContractAssertionNotCheckable => MessageTemplate::new(&[
            MessageTemplatePart::Text("a runtime check cannot establish "),
            MessageTemplatePart::Arg(DiagnosticArgName::UncheckableCondition),
            MessageTemplatePart::Text(", so it cannot be asserted"),
        ]),
        DiagnosticKind::CheckingContractAssertionUnderTotal => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a declaration that always completes normally cannot assert a postcondition",
        )]),
        DiagnosticKind::CheckingWriteSetExceeded => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this callable can change more than its declaration allows",
        )]),
        DiagnosticKind::CheckingConstantWritesOutside => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a const function can change only what its parameters and `self` lead to",
        )]),
        DiagnosticKind::CheckingContractConditionNotPortable => MessageTemplate::new(&[MessageTemplatePart::Text(
            "cannot represent this contract condition in a package interface",
        )]),
        DiagnosticKind::CheckingPostconditionNotProven => MessageTemplate::new(&[MessageTemplatePart::Text(
            "cannot verify this postcondition",
        )]),
        DiagnosticKind::CheckingEndedRequirementNotStated => MessageTemplate::new(&[
            MessageTemplatePart::Text("the body ends its "),
            MessageTemplatePart::Arg(DiagnosticArgName::ContractObligation),
            MessageTemplatePart::Text(", and `ensures(...)` doesn't say so"),
        ]),
        DiagnosticKind::CheckingTrustedObligationNotProven | DiagnosticKind::CheckingRequirementNotProven => {
            MessageTemplate::new(&[
                MessageTemplatePart::Text("cannot establish "),
                MessageTemplatePart::Arg(DiagnosticArgName::ContractObligation),
            ])
        }
        DiagnosticKind::BindingInvalidCallableAbi => MessageTemplate::new(BINDING_INVALID_CALLABLE_ABI),
        DiagnosticKind::BindingDuplicateCallableAbi => MessageTemplate::new(BINDING_DUPLICATE_CALLABLE_ABI),
        DiagnosticKind::BindingCyclicModuleExport => MessageTemplate::new(BINDING_CYCLIC_MODULE_EXPORT),
        DiagnosticKind::BindingCyclicTypeDefinition => MessageTemplate::new(BINDING_CYCLIC_TYPE_DEFINITION),
        DiagnosticKind::BindingInterfaceTargetMismatch => MessageTemplate::new(BINDING_INTERFACE_TARGET_MISMATCH),
        DiagnosticKind::BindingConflictingModuleExport => MessageTemplate::new(BINDING_CONFLICTING_MODULE_EXPORT),
        DiagnosticKind::BindingInvalidModuleExportTarget => MessageTemplate::new(BINDING_INVALID_MODULE_EXPORT_TARGET),
        DiagnosticKind::BindingInvalidBoxStoragePolicy => MessageTemplate::new(BINDING_INVALID_BOX_STORAGE_POLICY),
        DiagnosticKind::BindingGenericArgumentCountMismatch => {
            MessageTemplate::new(BINDING_GENERIC_ARGUMENT_COUNT_MISMATCH)
        }
        DiagnosticKind::BindingPanicArgumentCountMismatch => {
            MessageTemplate::new(BINDING_PANIC_ARGUMENT_COUNT_MISMATCH)
        }
        DiagnosticKind::BindingNamedPanicArgument => MessageTemplate::new(BINDING_NAMED_PANIC_ARGUMENT),
        DiagnosticKind::BindingSelfOutsideType => MessageTemplate::new(BINDING_SELF_OUTSIDE_TYPE),
        DiagnosticKind::BindingOldWithoutInput => MessageTemplate::new(&[MessageTemplatePart::Text(
            "`old` doesn't name a value by itself",
        )]),
        DiagnosticKind::BindingMisplacedParts => MessageTemplate::new(&[MessageTemplatePart::Text(
            "`parts self` isn't possible here",
        )]),
        DiagnosticKind::BindingNestedParts => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a loop over the parts of a value is inside another one",
        )]),
        DiagnosticKind::BindingConstructionWithoutParts => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a construction with `each` isn't possible here",
        )]),
        DiagnosticKind::BindingOldCalled => {
            MessageTemplate::new(&[MessageTemplatePart::Text("`old` isn't a function")])
        }
        DiagnosticKind::BindingOldInAssertedPostcondition => MessageTemplate::new(&[MessageTemplatePart::Text(
            "an asserted postcondition can't use `old`",
        )]),
        DiagnosticKind::BindingSelfMemberOutsideOld => {
            MessageTemplate::new(&[MessageTemplatePart::Text("`self` isn't a member here")])
        }
        DiagnosticKind::BindingYieldWithoutRegion => MessageTemplate::new(&[MessageTemplatePart::Text(
            "no expression around this `yield` takes its value",
        )]),
        DiagnosticKind::BindingLoopControlOutsideLoop => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
            MessageTemplatePart::Text(" is used outside a loop"),
        ]),
        DiagnosticKind::BindingUnaryOperatorCoversOperation => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
            MessageTemplatePart::Text(" applies to the result of the whole operation, not only to its left side"),
        ]),
        DiagnosticKind::BindingGenericApplicationRequiresName => {
            MessageTemplate::new(BINDING_GENERIC_APPLICATION_REQUIRES_NAME)
        }
        DiagnosticKind::BindingGenericArgumentMustBeType => MessageTemplate::new(BINDING_GENERIC_ARGUMENT_MUST_BE_TYPE),
        DiagnosticKind::BindingGenericArgumentMustBeConstant => {
            MessageTemplate::new(BINDING_GENERIC_ARGUMENT_MUST_BE_CONSTANT)
        }
        DiagnosticKind::BindingMalformedDirectiveArgument => MessageTemplate::new(BINDING_MALFORMED_DIRECTIVE_ARGUMENT),
        DiagnosticKind::CheckingDuplicateModuleContributionDirective => {
            MessageTemplate::new(CHECKING_DUPLICATE_MODULE_CONTRIBUTION_DIRECTIVE)
        }
        DiagnosticKind::EmissionMissingContribution => MessageTemplate::new(EMISSION_MISSING_CONTRIBUTION),
        DiagnosticKind::EmissionInvalidContribution => MessageTemplate::new(EMISSION_INVALID_CONTRIBUTION),
        DiagnosticKind::EmissionArtifactReadFailed => MessageTemplate::new(EMISSION_ARTIFACT_READ_FAILED),
        DiagnosticKind::EmissionArtifactOpenFailed => MessageTemplate::new(EMISSION_ARTIFACT_OPEN_FAILED),
        DiagnosticKind::EmissionArtifactWriteFailed => MessageTemplate::new(EMISSION_ARTIFACT_WRITE_FAILED),
        DiagnosticKind::EmissionArtifactFlushFailed => MessageTemplate::new(EMISSION_ARTIFACT_FLUSH_FAILED),
        DiagnosticKind::EmissionArtifactDigestMismatch => MessageTemplate::new(EMISSION_ARTIFACT_DIGEST_MISMATCH),
        DiagnosticKind::EmissionArtifactLengthMismatch => MessageTemplate::new(EMISSION_ARTIFACT_LENGTH_MISMATCH),
        DiagnosticKind::EmissionArtifactCommitFailed => MessageTemplate::new(EMISSION_ARTIFACT_COMMIT_FAILED),
        DiagnosticKind::EmissionManagedPublicationUnsupported => {
            MessageTemplate::new(EMISSION_MANAGED_PUBLICATION_UNSUPPORTED)
        }
        DiagnosticKind::EmissionGenerationCollision => MessageTemplate::new(EMISSION_GENERATION_COLLISION),
        DiagnosticKind::EmissionGenerationManifestInvalid => MessageTemplate::new(EMISSION_GENERATION_MANIFEST_INVALID),
        DiagnosticKind::RetainedArtifactLengthMismatch => MessageTemplate::new(&[
            MessageTemplatePart::Text("Retained build file "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(" contains "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualByteCount),
            MessageTemplatePart::Text(" bytes, but its manifest requires "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedByteCount),
            MessageTemplatePart::Text(" bytes"),
        ]),
        DiagnosticKind::RetainedArtifactDigestMismatch => MessageTemplate::new(&[
            MessageTemplatePart::Text("Retained build file "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(" has digest "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualArtifactDigest),
            MessageTemplatePart::Text(", but its manifest requires "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedArtifactDigest),
        ]),
        DiagnosticKind::RetainedGenerationInvalid => MessageTemplate::new(&[
            MessageTemplatePart::Text("Retained product state at "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(" failed validation: "),
            MessageTemplatePart::Arg(DiagnosticArgName::RetainedGenerationProblem),
        ]),
        DiagnosticKind::BuildStorageMetadataInvalid => MessageTemplate::new(&[
            MessageTemplatePart::Text("Cannot decode managed build metadata at "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(": found "),
            MessageTemplatePart::Arg(DiagnosticArgName::DocumentParseKind),
        ]),
        DiagnosticKind::BuildStorageRevisionMismatch => MessageTemplate::new(&[
            MessageTemplatePart::Text("Managed build metadata at "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(" uses revision "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualRevision),
            MessageTemplatePart::Text(", but this compiler requires revision "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedRevision),
        ]),
        DiagnosticKind::BuildStorageIoFailed => MessageTemplate::new(&[
            MessageTemplatePart::Text("Cannot "),
            MessageTemplatePart::Arg(DiagnosticArgName::StorageOperation),
            MessageTemplatePart::Text(" managed build state at "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(": "),
            MessageTemplatePart::Arg(DiagnosticArgName::IoErrorKind),
            MessageTemplatePart::Text("."),
        ]),
        DiagnosticKind::BuildStorageUnsafePath => MessageTemplate::new(&[
            MessageTemplatePart::Text("Managed build state at "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(
                " contains a link, traversal, or an unexpected file type. Cleanup left it untouched.",
            ),
        ]),
        DiagnosticKind::RetainedBuildStateUnavailable => MessageTemplate::new(&[
            MessageTemplatePart::Text("Retained build state at "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(" is unavailable because its retained files no longer exist."),
        ]),
        DiagnosticKind::BuildStorageCancelled => MessageTemplate::new(&[
            MessageTemplatePart::Text("Build-storage maintenance at "),
            MessageTemplatePart::Arg(DiagnosticArgName::FilePath),
            MessageTemplatePart::Text(" was cancelled. A subsequent operation can resume cleanup."),
        ]),
        DiagnosticKind::EmissionFailed => MessageTemplate::new(EMISSION_FAILED),
        DiagnosticKind::EmissionTargetMismatch => MessageTemplate::new(EMISSION_TARGET_MISMATCH),
        DiagnosticKind::EmissionProductMismatch => MessageTemplate::new(EMISSION_PRODUCT_MISMATCH),
        DiagnosticKind::CodegenUnsupportedTarget => MessageTemplate::new(CODEGEN_UNSUPPORTED_TARGET),
        DiagnosticKind::CodegenUnbuiltTarget => MessageTemplate::new(CODEGEN_UNBUILT_TARGET),
        DiagnosticKind::CodegenTargetMachineUnavailable => MessageTemplate::new(CODEGEN_TARGET_MACHINE_UNAVAILABLE),
        DiagnosticKind::CodegenUnsupportedArtifact => MessageTemplate::new(CODEGEN_UNSUPPORTED_ARTIFACT),
        DiagnosticKind::CodegenInvalidConfiguration => MessageTemplate::new(CODEGEN_INVALID_CONFIGURATION),
        DiagnosticKind::CodegenLimitExceeded => MessageTemplate::new(CODEGEN_LIMIT_EXCEEDED),
        DiagnosticKind::CodegenBackendLibraryFailed => MessageTemplate::new(CODEGEN_BACKEND_LIBRARY_FAILED),
        DiagnosticKind::CodegenBackendToolExited => MessageTemplate::new(CODEGEN_BACKEND_TOOL_EXITED),
        DiagnosticKind::CodegenArtifactConstructionFailed => MessageTemplate::new(CODEGEN_ARTIFACT_CONSTRUCTION_FAILED),
        DiagnosticKind::NativeProductPreparationFailed => MessageTemplate::new(NATIVE_PRODUCT_PREPARATION_FAILED),
        DiagnosticKind::LinkerUnsupportedTarget => MessageTemplate::new(LINKER_UNSUPPORTED_TARGET),
        DiagnosticKind::LinkerUnsupportedProduct => MessageTemplate::new(LINKER_UNSUPPORTED_PRODUCT),
        DiagnosticKind::LinkerUnsupportedInput => MessageTemplate::new(LINKER_UNSUPPORTED_INPUT),
        DiagnosticKind::LinkerUnsupportedInputMode => MessageTemplate::new(LINKER_UNSUPPORTED_INPUT_MODE),
        DiagnosticKind::LinkerUnsupportedOutput => MessageTemplate::new(LINKER_UNSUPPORTED_OUTPUT),
        DiagnosticKind::LinkerUnsupportedSearchPath => MessageTemplate::new(LINKER_UNSUPPORTED_SEARCH_PATH),
        DiagnosticKind::LinkerUnsupportedLinkModel => MessageTemplate::new(LINKER_UNSUPPORTED_LINK_MODEL),
        DiagnosticKind::LinkerUnsupportedDeadStrip => MessageTemplate::new(LINKER_UNSUPPORTED_DEAD_STRIP),
        DiagnosticKind::LinkerUnsupportedSectionGarbageCollection => {
            MessageTemplate::new(LINKER_UNSUPPORTED_SECTION_GARBAGE_COLLECTION)
        }
        DiagnosticKind::LinkerUnsupportedDebug => MessageTemplate::new(LINKER_UNSUPPORTED_DEBUG),
        DiagnosticKind::LinkerUnsupportedSubsystem => MessageTemplate::new(LINKER_UNSUPPORTED_SUBSYSTEM),
        DiagnosticKind::LinkerUnsupportedSymbol => MessageTemplate::new(LINKER_UNSUPPORTED_SYMBOL),
        DiagnosticKind::LinkerUnsupportedStartup => MessageTemplate::new(LINKER_UNSUPPORTED_STARTUP),
        DiagnosticKind::LinkerUnsupportedRuntime => MessageTemplate::new(LINKER_UNSUPPORTED_RUNTIME),
        DiagnosticKind::LinkerUnsupportedOptimization => MessageTemplate::new(LINKER_UNSUPPORTED_OPTIMIZATION),
        DiagnosticKind::LinkerDriverUnavailable => MessageTemplate::new(LINKER_DRIVER_UNAVAILABLE),
        DiagnosticKind::LinkerDriverIncompatible => MessageTemplate::new(LINKER_DRIVER_INCOMPATIBLE),
        DiagnosticKind::LinkerInputMissing => MessageTemplate::new(LINKER_INPUT_MISSING),
        DiagnosticKind::LinkerInputReadFailed => MessageTemplate::new(LINKER_INPUT_READ_FAILED),
        DiagnosticKind::LinkerOutputReadFailed => MessageTemplate::new(LINKER_OUTPUT_READ_FAILED),
        DiagnosticKind::LinkerStaleOutputRemovalFailed => MessageTemplate::new(LINKER_STALE_OUTPUT_REMOVAL_FAILED),
        DiagnosticKind::LinkerResponseFileFailed => MessageTemplate::new(LINKER_RESPONSE_FILE_FAILED),
        DiagnosticKind::LinkerInvocationFailed => MessageTemplate::new(LINKER_INVOCATION_FAILED),
        DiagnosticKind::LinkerExternalToolIoFailed => MessageTemplate::new(LINKER_EXTERNAL_TOOL_IO_FAILED),
        DiagnosticKind::LinkerExternalToolContractFailed => MessageTemplate::new(LINKER_EXTERNAL_TOOL_CONTRACT_FAILED),
        DiagnosticKind::LinkerExternalToolExitedUnsuccessfully => {
            MessageTemplate::new(LINKER_EXTERNAL_TOOL_EXITED_UNSUCCESSFULLY)
        }
        DiagnosticKind::LinkerOutputMissing => MessageTemplate::new(LINKER_OUTPUT_MISSING),
        DiagnosticKind::LinkerOutputInvalid => MessageTemplate::new(LINKER_OUTPUT_INVALID),
        DiagnosticKind::LinkerResourceExhausted => MessageTemplate::new(LINKER_RESOURCE_EXHAUSTED),
        DiagnosticKind::LinkerArgumentNotUnicode => MessageTemplate::new(LINKER_ARGUMENT_NOT_UNICODE),
        DiagnosticKind::LinkerOptimizationReportInvalid => MessageTemplate::new(LINKER_OPTIMIZATION_REPORT_INVALID),
        DiagnosticKind::InterfaceInvalidMagic
        | DiagnosticKind::InterfaceUnsupportedFormatRevision
        | DiagnosticKind::InterfaceUnsupportedLanguageRevision
        | DiagnosticKind::InterfaceUnsupportedEncoding
        | DiagnosticKind::InterfaceValidationFailed
        | DiagnosticKind::InterfaceHashMismatch
        | DiagnosticKind::InterfaceSectionChecksumMismatch
        | DiagnosticKind::InterfaceResourceLimitExceeded
        | DiagnosticKind::InterfacePackageIdentityMismatch
        | DiagnosticKind::InterfaceProductIdentityMismatch
        | DiagnosticKind::InterfaceDuplicatePackage
        | DiagnosticKind::InterfaceMissingDependency
        | DiagnosticKind::InterfaceDependencyProductMismatch
        | DiagnosticKind::InterfaceDependencyContentMismatch
        | DiagnosticKind::InterfaceSymbolReferenceInvalid
        | DiagnosticKind::InterfaceDependencyReferenceInvalid
        | DiagnosticKind::InterfaceDependencySymbolMissing
        | DiagnosticKind::InterfaceCompilerDeclarationExported
        | DiagnosticKind::InterfaceSymbolGraphInvalid
        | DiagnosticKind::InterfaceSymbolCapacityExceeded
        | DiagnosticKind::InterfaceSemanticSymbolUnresolved
        | DiagnosticKind::InterfaceSemanticSymbolKindInvalid
        | DiagnosticKind::InterfaceSemanticValueGraphInvalid
        | DiagnosticKind::InterfaceSemanticValueInvalid
        | DiagnosticKind::InterfaceConstantCallableBodyUnavailable
        | DiagnosticKind::InterfaceExecutableTemplateUnavailable => interface_diagnostic_template(kind),
    }
}

// rust-style: allow(function-too-large, reason = "the locale note catalog is intentionally one exhaustive flat mapping")
pub(crate) const fn note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::SourceFileMustBeReadable
        | DiagnosticNoteKind::SourceMustBeUtf8
        | DiagnosticNoteKind::SourceMustMatchFormatterOutput
        | DiagnosticNoteKind::SourceIdsAreCompact
        | DiagnosticNoteKind::SourceTextOffsetsAreCompact
        | DiagnosticNoteKind::SourceInputRequired
        | DiagnosticNoteKind::SourceInputNeedsStableIdentity => source_note_template(kind),
        DiagnosticNoteKind::WorkerBudgetMustBePositive => MessageTemplate::new(NOTE_WORKER_BUDGET_MUST_BE_POSITIVE),
        DiagnosticNoteKind::PackageIdentityMustBeValid => MessageTemplate::new(NOTE_PACKAGE_IDENTITY_MUST_BE_VALID),
        DiagnosticNoteKind::PackageVersionMustBeValid => MessageTemplate::new(NOTE_PACKAGE_VERSION_MUST_BE_VALID),
        DiagnosticNoteKind::CharacterNotAccepted
        | DiagnosticNoteKind::BomOnlyAllowedAtStart
        | DiagnosticNoteKind::LineBreaksMustBeLfOrCrlf
        | DiagnosticNoteKind::IdentifiersMustBeAscii
        | DiagnosticNoteKind::IdentifierSpellingMustBeValid
        | DiagnosticNoteKind::OnlyImaginaryNumericSuffix
        | DiagnosticNoteKind::CharacterLiteralMustContainOneScalar
        | DiagnosticNoteKind::CharacterLiteralNeedsTerminator
        | DiagnosticNoteKind::StringLiteralNeedsTerminator
        | DiagnosticNoteKind::FollowMultilineStringLayout
        | DiagnosticNoteKind::EscapeTemplateBraces
        | DiagnosticNoteKind::EscapeMustBeKnown
        | DiagnosticNoteKind::UnicodeEscapeMustBeScalar
        | DiagnosticNoteKind::BlockCommentNeedsTerminator => lexical_note_template(kind),
        DiagnosticNoteKind::CallableAbiDirectiveMustNameSupportedAbi
        | DiagnosticNoteKind::DirectiveArgumentMustHaveCompleteForm
        | DiagnosticNoteKind::UseTargetPropertiesInGate
        | DiagnosticNoteKind::WriteOneConditionInGate => directive_note_template(kind),
        DiagnosticNoteKind::ModuleDependencyRequiresUsing
        | DiagnosticNoteKind::RemoveUnusedUsing
        | DiagnosticNoteKind::DiscardUnreadVariable
        | DiagnosticNoteKind::RemoveUnreadStore
        | DiagnosticNoteKind::ImportImplementation
        | DiagnosticNoteKind::StandardLibraryDependencyRequired
        | DiagnosticNoteKind::AddTrustedToModule
        | DiagnosticNoteKind::AddTrustedForInternalUse
        | DiagnosticNoteKind::RemoveTrustedFromModule
        | DiagnosticNoteKind::AcceptTrustedCode
        | DiagnosticNoteKind::AcceptUnofficialToolchain
        | DiagnosticNoteKind::ReinstallToolchain
        | DiagnosticNoteKind::UnofficialToolchainIsTrusted
        | DiagnosticNoteKind::RemoveTrustedFromPackageEntry
        | DiagnosticNoteKind::NameBelongsOutsideFile
        | DiagnosticNoteKind::NameByFullPath
        | DiagnosticNoteKind::SimilarName
        | DiagnosticNoteKind::BraySpelling
        | DiagnosticNoteKind::NameVariantByUnion
        | DiagnosticNoteKind::TypeParameterWithoutMember
        | DiagnosticNoteKind::AskForTraitWithMember
        | DiagnosticNoteKind::ReadMemberWithoutCall
        | DiagnosticNoteKind::FindElementByMember
        | DiagnosticNoteKind::TypeWithoutMember
        | DiagnosticNoteKind::TakePresentValue
        | DiagnosticNoteKind::TypeWithoutEnter
        | DiagnosticNoteKind::WriteFullPath => module_note_template(kind),
        DiagnosticNoteKind::WriteLet
        | DiagnosticNoteKind::ReturnError
        | DiagnosticNoteKind::EndWithScope
        | DiagnosticNoteKind::LoopWithBreak
        | DiagnosticNoteKind::LoopWhileNot
        | DiagnosticNoteKind::MarkTrustedCall
        | DiagnosticNoteKind::ParenthesizeAssertion
        | DiagnosticNoteKind::WriteBodyInBraces
        | DiagnosticNoteKind::WriteListFromArray
        | DiagnosticNoteKind::WriteElseIf
        | DiagnosticNoteKind::WriteStepByOne
        | DiagnosticNoteKind::WriteRangeBeforeEnd
        | DiagnosticNoteKind::WriteConditionalValue
        | DiagnosticNoteKind::WriteLambda
        | DiagnosticNoteKind::WriteMatchArms
        | DiagnosticNoteKind::WriteRangeLoop
        | DiagnosticNoteKind::WriteLoopPattern
        | DiagnosticNoteKind::WriteNameBeforeType
        | DiagnosticNoteKind::WriteTypeOfName
        | DiagnosticNoteKind::UseSelfWithoutParameter
        | DiagnosticNoteKind::CallWithoutExclamationMark
        | DiagnosticNoteKind::UnwrapNullable
        | DiagnosticNoteKind::ConstructWithoutNew
        | DiagnosticNoteKind::GuardPatternRange
        | DiagnosticNoteKind::WriteArrayType
        | DiagnosticNoteKind::WriteTraitInParentheses => foreign_form_note_template(kind),
        DiagnosticNoteKind::SelfRequiresEnclosingType => MessageTemplate::new(NOTE_SELF_REQUIRES_ENCLOSING_TYPE),
        DiagnosticNoteKind::NameInputAfterOld => MessageTemplate::new(NOTE_NAME_INPUT_AFTER_OLD),
        DiagnosticNoteKind::WritePathFromOld => MessageTemplate::new(NOTE_WRITE_PATH_FROM_OLD),
        DiagnosticNoteKind::KeepEarlierValueInBody => MessageTemplate::new(NOTE_KEEP_EARLIER_VALUE_IN_BODY),
        DiagnosticNoteKind::SelfMemberBelongsToOld => MessageTemplate::new(NOTE_SELF_MEMBER_BELONGS_TO_OLD),
        DiagnosticNoteKind::GenericArgumentRequiresType => MessageTemplate::new(NOTE_GENERIC_ARGUMENT_REQUIRES_TYPE),
        DiagnosticNoteKind::ExplicitDiscardAcknowledgesResult
        | DiagnosticNoteKind::YieldBelongsToRegion
        | DiagnosticNoteKind::LoopControlBelongsToLoop
        | DiagnosticNoteKind::KeywordCoversWholeExpression
        | DiagnosticNoteKind::SeparateStarFromTargetSelection
        | DiagnosticNoteKind::PanicRequiresOneMessage
        | DiagnosticNoteKind::PanicMessageRequiresPositionalArgument
        | DiagnosticNoteKind::PropagationBoundaryMustMatch
        | DiagnosticNoteKind::PropagateNullableValue
        | DiagnosticNoteKind::PropagateResult
        | DiagnosticNoteKind::ConvertNumberByRule
        | DiagnosticNoteKind::ConstructFromFields
        | DiagnosticNoteKind::ConstructVariant
        | DiagnosticNoteKind::DereferenceCallable
        | DiagnosticNoteKind::TargetSelectionNeedsIndirection => expression_note_template(kind),
        DiagnosticNoteKind::RefutablePatternRequiresConditionalContext
        | DiagnosticNoteKind::PatternTestMustNotBind
        | DiagnosticNoteKind::MatchPayloadFieldsByName
        | DiagnosticNoteKind::MatchPresentValue => pattern_note_template(kind),
        DiagnosticNoteKind::TypeInferenceNeedsConstraint => MessageTemplate::new(NOTE_TYPE_INFERENCE_NEEDS_CONSTRAINT),
        DiagnosticNoteKind::BlockEndGivesUnit => MessageTemplate::new(NOTE_BLOCK_END_GIVES_UNIT),
        DiagnosticNoteKind::ImplementTraitOfView => MessageTemplate::new(NOTE_IMPLEMENT_TRAIT_OF_VIEW),
        DiagnosticNoteKind::BoxDisposableValueInView => MessageTemplate::new(NOTE_BOX_DISPOSABLE_VALUE_IN_VIEW),
        DiagnosticNoteKind::WriteViewOfTrait => MessageTemplate::new(NOTE_WRITE_VIEW_OF_TRAIT),
        DiagnosticNoteKind::ConsumeOwnedView => MessageTemplate::new(NOTE_CONSUME_OWNED_VIEW),
        DiagnosticNoteKind::ConstantExpressionMustBeEvaluable
        | DiagnosticNoteKind::ConstantReadsOnlyConstants
        | DiagnosticNoteKind::PassValueToLambda
        | DiagnosticNoteKind::ConstantDefaultMustBeEvaluable
        | DiagnosticNoteKind::ReduceConstantEvaluationWork
        | DiagnosticNoteKind::ReplaceConstantRecursion
        | DiagnosticNoteKind::ConstantCallArgumentsMustSatisfyRequirements
        | DiagnosticNoteKind::BreakConstantCycle
        | DiagnosticNoteKind::ConstantMustNotPanic
        | DiagnosticNoteKind::PredicateControlFlowRequiresConstHelper
        | DiagnosticNoteKind::ConstantOperationNeedsAcceptedOperands => constant_note_template(kind),
        DiagnosticNoteKind::BorrowMentionedInput
        | DiagnosticNoteKind::RemoveOutsideWrite
        | DiagnosticNoteKind::BorrowEntryShared
        | DiagnosticNoteKind::NameOwnedEntryValue
        | DiagnosticNoteKind::ResultBorrowRequiresDeclaration
        | DiagnosticNoteKind::StoredBorrowRequiresOwnedInput
        | DiagnosticNoteKind::NameExternalInBorrows
        | DiagnosticNoteKind::ReturnExternalBorrow
        | DiagnosticNoteKind::StoreValueWithoutBorrows
        | DiagnosticNoteKind::StoreBorrowElsewhere
        | DiagnosticNoteKind::PutBorrowedPartFirst
        | DiagnosticNoteKind::StateSelfContainedOrOwnStorage
        | DiagnosticNoteKind::StoreCopyOrOwnStorage
        | DiagnosticNoteKind::LimitCallableWrites
        | DiagnosticNoteKind::ConvertCallableContract
        | DiagnosticNoteKind::KeepCallableTypeClauses
        | DiagnosticNoteKind::UseExpectedParameterName
        | DiagnosticNoteKind::MakeStringOfTemplate
        | DiagnosticNoteKind::StateEndInCallableType
        | DiagnosticNoteKind::UseSameImplementation
        | DiagnosticNoteKind::WriteMovedValueBack
        | DiagnosticNoteKind::KeepIsolatedStorageUnreached
        | DiagnosticNoteKind::VouchInTrustedPostcondition
        | DiagnosticNoteKind::PassIsolatedStorage
        | DiagnosticNoteKind::RequireStatedIsolation
        | DiagnosticNoteKind::EscapingStorageDependencyResolution
        | DiagnosticNoteKind::LimitResultBorrows
        | DiagnosticNoteKind::LimitWrittenStorage
        | DiagnosticNoteKind::NameChangedStorage
        | DiagnosticNoteKind::AllowUnlimitedCode
        | DiagnosticNoteKind::TakeDefaultSourceByBorrow => dependency_note_template(kind),
        DiagnosticNoteKind::BreakStaticCycle
        | DiagnosticNoteKind::MarkStaticThreadLocal
        | DiagnosticNoteKind::EndStaticAnywhere
        | DiagnosticNoteKind::GuardSelfContainedContent
        | DiagnosticNoteKind::KeepMainThreadStateOwned
        | DiagnosticNoteKind::ShareProductStatic
        | DiagnosticNoteKind::FixStaticSelfReferenceArguments
        | DiagnosticNoteKind::NameStaticInBorrows
        | DiagnosticNoteKind::NameStaticContentsInBorrows
        | DiagnosticNoteKind::ReturnStaticBorrow
        | DiagnosticNoteKind::MeetStaticConstraints => static_note_template(kind),
        DiagnosticNoteKind::DropTotalOrTakeAnotherType => MessageTemplate::new(NOTE_DROP_TOTAL_OR_TAKE_ANOTHER_TYPE),
        DiagnosticNoteKind::KeepSharedOwnerOutside => MessageTemplate::new(NOTE_KEEP_SHARED_OWNER_OUTSIDE),
        DiagnosticNoteKind::CopyContractRequirements => MessageTemplate::new(NOTE_COPY_CONTRACT_REQUIREMENTS),
        DiagnosticNoteKind::ExecutionRequirementEvidenceRequired
        | DiagnosticNoteKind::StorageEvidenceRequired
        | DiagnosticNoteKind::TrustedObligationEvidenceRequired
        | DiagnosticNoteKind::ReachedValueRequirement
        | DiagnosticNoteKind::StateEndOfRequirement
        | DiagnosticNoteKind::LifecycleRequirementFromType
        | DiagnosticNoteKind::RequireConditionOfSubjectType
        | DiagnosticNoteKind::RequirementEvidenceRequired
        | DiagnosticNoteKind::CompileTimeRequirementEvidenceRequired
        | DiagnosticNoteKind::TrustedWitnessTransferRequired
        | DiagnosticNoteKind::FollowTraitRequirement
        | DiagnosticNoteKind::StateEndInTrait
        | DiagnosticNoteKind::FalseAssertedCondition => requirement_note_template(kind),
        DiagnosticNoteKind::SelectionMustBeDisambiguated => MessageTemplate::new(NOTE_SELECTION_MUST_BE_DISAMBIGUATED),
        DiagnosticNoteKind::ConstructArrayElementsIndividually
        | DiagnosticNoteKind::ArrayGeneratorMustYieldOncePerElement
        | DiagnosticNoteKind::ArrayGeneratorMustNotBreak
        | DiagnosticNoteKind::YieldOncePerPart
        | DiagnosticNoteKind::PartsConstructionMustNotBreak
        | DiagnosticNoteKind::ArrayGeneratorNeedsCountedSource
        | DiagnosticNoteKind::ArrayGeneratorSourceMustMatchLength => array_generator_note_template(kind),
        DiagnosticNoteKind::CopyPackedValueBeforeBorrow => MessageTemplate::new(NOTE_COPY_PACKED_VALUE_BEFORE_BORROW),
        DiagnosticNoteKind::SelectNewerCpu
        | DiagnosticNoteKind::LinkPlanContext
        | DiagnosticNoteKind::ExternalToolExitRequiresCorrection
        | DiagnosticNoteKind::RuntimeArtifactMustBeUsable
        | DiagnosticNoteKind::ExecutableEntrypointRequired
        | DiagnosticNoteKind::EntrypointDirectiveRequiresExecutableProduct
        | DiagnosticNoteKind::DocumentFailureLocation
        | DiagnosticNoteKind::RebuildRetainedProduct
        | DiagnosticNoteKind::CopyLlvmLibraryToCompiler => product_note_template(kind),
        DiagnosticNoteKind::CallbackStateRequirements => MessageTemplate::new(NOTE_CALLBACK_STATE_REQUIREMENTS),
        DiagnosticNoteKind::InterfaceDependencyContext => MessageTemplate::new(NOTE_INTERFACE_DEPENDENCY_CONTEXT),
        DiagnosticNoteKind::AsynchronousCallableRequired => MessageTemplate::new(NOTE_ASYNCHRONOUS_CALLABLE_REQUIRED),
        DiagnosticNoteKind::WrapMethodInLambda => MessageTemplate::new(NOTE_WRAP_METHOD_IN_LAMBDA),
        DiagnosticNoteKind::NameOverloadedFunction => MessageTemplate::new(NOTE_NAME_OVERLOADED_FUNCTION),
        DiagnosticNoteKind::ProductEntryRequirements => MessageTemplate::new(NOTE_PRODUCT_ENTRY_REQUIREMENTS),
        DiagnosticNoteKind::TestEntryRequirements => MessageTemplate::new(NOTE_TEST_ENTRY_REQUIREMENTS),
        DiagnosticNoteKind::TestDirectiveRequirements => MessageTemplate::new(NOTE_TEST_DIRECTIVE_REQUIREMENTS),
        DiagnosticNoteKind::UniqueTestIdentityRequired => MessageTemplate::new(NOTE_UNIQUE_TEST_IDENTITY_REQUIRED),
        DiagnosticNoteKind::PublicDependencyRequired => MessageTemplate::new(NOTE_PUBLIC_DEPENDENCY_REQUIRED),
        DiagnosticNoteKind::RequireDisposableType => MessageTemplate::new(NOTE_REQUIRE_DISPOSABLE_TYPE),
        DiagnosticNoteKind::ResolveFinalization => MessageTemplate::new(NOTE_RESOLVE_FINALIZATION),
        DiagnosticNoteKind::CallFinishingMethod => MessageTemplate::new(NOTE_CALL_FINISHING_METHOD),
        DiagnosticNoteKind::YieldFromScopedBody => MessageTemplate::new(NOTE_YIELD_FROM_SCOPED_BODY),
        DiagnosticNoteKind::ReturnRequiredResult => MessageTemplate::new(NOTE_RETURN_REQUIRED_RESULT),
        DiagnosticNoteKind::AddElseBody => MessageTemplate::new(NOTE_ADD_ELSE_BODY),
        DiagnosticNoteKind::ParenthesizeBoxedArray => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Brackets after `box` name where the value is stored. Write the type of an array or a slice in parentheses, as in `box ([u8; 4])`.",
        )]),
        DiagnosticNoteKind::ParenthesizeLeadingBlock => MessageTemplate::new(NOTE_PARENTHESIZE_LEADING_BLOCK),
        DiagnosticNoteKind::MatchRefutableBinding => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A `let` has no `else`. Use a `match` that leaves the block when the pattern rejects the value, as in `let item = match value { case ?item { yield item; } case none { return; } };`.",
        )]),
        DiagnosticNoteKind::EndBlockExpression => MessageTemplate::new(&[MessageTemplatePart::Text(
            "An expression in a block ends with `;`. If it gives the value of the block, write `yield` before it, or `return` if it gives the result of the function.",
        )]),
        DiagnosticNoteKind::ParenthesizeComparison
        | DiagnosticNoteKind::ComparePresentValue
        | DiagnosticNoteKind::CompareWhatViewOrCallableGives
        | DiagnosticNoteKind::MeetTraitRefinement
        | DiagnosticNoteKind::RequirePresentTraitResult => comparison_note_template(kind),
        DiagnosticNoteKind::GiveRequiredType => MessageTemplate::new(&[
            MessageTemplatePart::Text("This call gives the type `"),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text("` where the `with(...)` clause of the function needs `"),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
            MessageTemplatePart::Text("`."),
        ]),
        DiagnosticNoteKind::MeetGenericCondition => MessageTemplate::new(&[
            MessageTemplatePart::Text("This call has to meet "),
            MessageTemplatePart::Arg(DiagnosticArgName::AssertedCondition),
            MessageTemplatePart::Text(", a condition in the `with(...)` clause of the function."),
        ]),
        DiagnosticNoteKind::GuardIntegerOperation => MessageTemplate::new(NOTE_GUARD_INTEGER_OPERATION),
        DiagnosticNoteKind::ShrinkRecursiveArgument
        | DiagnosticNoteKind::BoundLoopCounter
        | DiagnosticNoteKind::CheckBeforePanickingOperation
        | DiagnosticNoteKind::CompareIndexWithLength
        | DiagnosticNoteKind::CallPromisingDeclaration
        | DiagnosticNoteKind::ReturnOnPromisedPaths
        | DiagnosticNoteKind::ChangeLocalCopy
        | DiagnosticNoteKind::EstablishPostcondition
        | DiagnosticNoteKind::PromiseWhatTraitPromises
        | DiagnosticNoteKind::RemoveAssertionUnderTotal
        | DiagnosticNoteKind::RemoveUncheckableAssertion => promise_note_template(kind),
        DiagnosticNoteKind::StatePortableCondition => MessageTemplate::new(NOTE_STATE_PORTABLE_CONDITION),
        DiagnosticNoteKind::StateConditionWithoutCycle => MessageTemplate::new(NOTE_STATE_CONDITION_WITHOUT_CYCLE),
        DiagnosticNoteKind::NameArgument
        | DiagnosticNoteKind::SupplyInput
        | DiagnosticNoteKind::UseInputName
        | DiagnosticNoteKind::ConvertNumber
        | DiagnosticNoteKind::TypeNumber
        | DiagnosticNoteKind::LendValue
        | DiagnosticNoteKind::ReadBorrowedValue => argument_note_template(kind),
        DiagnosticNoteKind::DeclareTrustedCapability => MessageTemplate::new(NOTE_DECLARE_TRUSTED_CAPABILITY),
        DiagnosticNoteKind::AddTrustBoundary => MessageTemplate::new(NOTE_ADD_TRUST_BOUNDARY),
        DiagnosticNoteKind::RemoveTrustBoundary => MessageTemplate::new(NOTE_REMOVE_TRUST_BOUNDARY),
        DiagnosticNoteKind::KeepUniqueValueInStatic => MessageTemplate::new(NOTE_KEEP_UNIQUE_VALUE_IN_STATIC),
        DiagnosticNoteKind::ShowElementsDiffer => MessageTemplate::new(NOTE_SHOW_ELEMENTS_DIFFER),
        DiagnosticNoteKind::FinishBorrowBeforeAccess => MessageTemplate::new(NOTE_FINISH_BORROW_BEFORE_ACCESS),
        DiagnosticNoteKind::LetOneValueBorrowTheOther => MessageTemplate::new(NOTE_LET_ONE_VALUE_BORROW_THE_OTHER),
        DiagnosticNoteKind::MakeStorageMutable => MessageTemplate::new(NOTE_MAKE_STORAGE_MUTABLE),
        DiagnosticNoteKind::MakeFieldMutable => MessageTemplate::new(NOTE_MAKE_FIELD_MUTABLE),
        DiagnosticNoteKind::WriteThroughBorrow => MessageTemplate::new(NOTE_WRITE_THROUGH_BORROW),
        DiagnosticNoteKind::AssignToNamedStorage => MessageTemplate::new(NOTE_ASSIGN_TO_NAMED_STORAGE),
        DiagnosticNoteKind::TakeOwnershipOrCopy => MessageTemplate::new(NOTE_TAKE_OWNERSHIP_OR_COPY),
        DiagnosticNoteKind::BorrowUnsizedStorage => MessageTemplate::new(NOTE_BORROW_UNSIZED_STORAGE),
        DiagnosticNoteKind::NullableTypeRequired => MessageTemplate::new(NOTE_NULLABLE_TYPE_REQUIRED),
        DiagnosticNoteKind::CheckActiveVariant => MessageTemplate::new(NOTE_CHECK_ACTIVE_VARIANT),
        DiagnosticNoteKind::CheckValuePresence => MessageTemplate::new(NOTE_CHECK_VALUE_PRESENCE),
        DiagnosticNoteKind::FinishBeforeSynchronousEnd => MessageTemplate::new(NOTE_FINISH_BEFORE_SYNCHRONOUS_END),
        DiagnosticNoteKind::RestoreMovedPart => MessageTemplate::new(NOTE_RESTORE_MOVED_PART),
        DiagnosticNoteKind::StoreCleanupValueElsewhere => MessageTemplate::new(NOTE_STORE_CLEANUP_VALUE_ELSEWHERE),
        DiagnosticNoteKind::LimitDestructorCallEffects => MessageTemplate::new(NOTE_LIMIT_DESTRUCTOR_CALL_EFFECTS),
        DiagnosticNoteKind::EndValueBeforeAwait => MessageTemplate::new(NOTE_END_VALUE_BEFORE_AWAIT),
        DiagnosticNoteKind::ShrinkCursorBeforeElement => MessageTemplate::new(NOTE_SHRINK_CURSOR_BEFORE_ELEMENT),
        DiagnosticNoteKind::KeepRemainingExact => MessageTemplate::new(NOTE_KEEP_REMAINING_EXACT),
        DiagnosticNoteKind::MarkTrustedPredicate => MessageTemplate::new(NOTE_MARK_TRUSTED_PREDICATE),
        DiagnosticNoteKind::DeclareOppositePredicate => MessageTemplate::new(NOTE_DECLARE_OPPOSITE_PREDICATE),
        DiagnosticNoteKind::GenericArgumentCountMustMatch
        | DiagnosticNoteKind::GenericApplicationRequiresDeclaredName
        | DiagnosticNoteKind::GenericArgumentRequiresConstant
        | DiagnosticNoteKind::MoveConditionToType
        | DiagnosticNoteKind::ContainSameOrSmallerTypes
        | DiagnosticNoteKind::TypeLayoutDirectiveForms
        | DiagnosticNoteKind::UnionTagDirectiveForms
        | DiagnosticNoteKind::StoredTypeRequiresIndirection
        | DiagnosticNoteKind::StateConditionForTypeParameters
        | DiagnosticNoteKind::CallNeedsTypeCondition
        | DiagnosticNoteKind::WriteGenericArguments
        | DiagnosticNoteKind::ChangeFieldTypeOrStateCondition
        | DiagnosticNoteKind::NameUnmetTypeConstraint
        | DiagnosticNoteKind::MeetTypeConstraints
        | DiagnosticNoteKind::StoreRecursiveFieldIndirectly => type_note_template(kind),
        DiagnosticNoteKind::NameTraitArguments
        | DiagnosticNoteKind::IterateOverBorrowedValue
        | DiagnosticNoteKind::StoreValueBeforeLoop
        | DiagnosticNoteKind::MoveIterationSource
        | DiagnosticNoteKind::ImplementLackedTrait
        | DiagnosticNoteKind::TakeTraitFromParts
        | DiagnosticNoteKind::JoinTextsWithTemplate
        | DiagnosticNoteKind::UsePresentValue
        | DiagnosticNoteKind::AwaitFuture
        | DiagnosticNoteKind::HandleResult
        | DiagnosticNoteKind::ParenthesizeTriedValue
        | DiagnosticNoteKind::GiveResult
        | DiagnosticNoteKind::FormatValue
        | DiagnosticNoteKind::CompareNumber
        | DiagnosticNoteKind::ParseNumber
        | DiagnosticNoteKind::IterateOverCharacters
        | DiagnosticNoteKind::DeclareResultType
        | DiagnosticNoteKind::ConstrainTypeParameter
        | DiagnosticNoteKind::ImplementForSatisfyingTypes
        | DiagnosticNoteKind::MeetTraitConstraints
        | DiagnosticNoteKind::ConstrainRefinedTrait
        | DiagnosticNoteKind::MeetMemberImplementation
        | DiagnosticNoteKind::SeparateOverlappingImplementations
        | DiagnosticNoteKind::AddBehaviorOutsideType
        | DiagnosticNoteKind::GroupImplementationOverloads
        | DiagnosticNoteKind::ListMatchingImplementations
        | DiagnosticNoteKind::ListInOneOverloadFamily
        | DiagnosticNoteKind::DistinguishOverloadArms
        | DiagnosticNoteKind::ImplementFiniteIterator
        | DiagnosticNoteKind::NeedTraitForSmallerTypes
        | DiagnosticNoteKind::ImplementRefinedTrait
        | DiagnosticNoteKind::RefineTraitItself
        | DiagnosticNoteKind::DeclareCopyableParts
        | DiagnosticNoteKind::ImplementTraitNotFromParts
        | DiagnosticNoteKind::NamePartsTraitOnce
        | DiagnosticNoteKind::UsePartsInMarkedImplementation
        | DiagnosticNoteKind::SeparatePartsLoops
        | DiagnosticNoteKind::ConstructFromParts
        | DiagnosticNoteKind::ImplementForTypeParameter
        | DiagnosticNoteKind::KeepPartInLoop
        | DiagnosticNoteKind::ImplementTraitForPart
        | DiagnosticNoteKind::ChooseTraitSource
        | DiagnosticNoteKind::LeaveOutPartTrait
        | DiagnosticNoteKind::UseStructForTuple
        | DiagnosticNoteKind::UseTypeDirective
        | DiagnosticNoteKind::ImplementConversion
        | DiagnosticNoteKind::UseBuiltInImplementation => implementation_note_template(kind),
    }
}

/// Returns the notes about how an argument or another value is written for its place.
const fn argument_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::ConvertNumber => MessageTemplate::new(&[
            MessageTemplatePart::Text("Write "),
            MessageTemplatePart::Arg(DiagnosticArgName::ConvertedNumber),
            MessageTemplatePart::Text(". A number changes its type only where the code says so."),
        ]),
        DiagnosticNoteKind::TypeNumber => MessageTemplate::new(&[
            MessageTemplatePart::Text("Write "),
            MessageTemplatePart::Arg(DiagnosticArgName::ConvertedNumber),
            MessageTemplatePart::Text(" where "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(
                " gets its value. A number has a default type where nothing else says which one it is.",
            ),
        ]),
        DiagnosticNoteKind::LendValue => MessageTemplate::new(&[
            MessageTemplatePart::Text("Write "),
            MessageTemplatePart::Arg(DiagnosticArgName::BorrowExpression),
            MessageTemplatePart::Text(" to lend the value."),
        ]),
        DiagnosticNoteKind::ReadBorrowedValue => MessageTemplate::new(&[
            MessageTemplatePart::Text("Write "),
            MessageTemplatePart::Arg(DiagnosticArgName::BorrowExpression),
            MessageTemplatePart::Text(" to use the value behind the borrow."),
        ]),
        DiagnosticNoteKind::NameArgument => MessageTemplate::new(NOTE_NAME_ARGUMENT),
        DiagnosticNoteKind::SupplyInput => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" has the type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
        ]),
        DiagnosticNoteKind::UseInputName => MessageTemplate::new(&[
            MessageTemplatePart::Text("possible names: "),
            MessageTemplatePart::Arg(DiagnosticArgName::InputNames),
        ]),
        _ => panic!("only a note about how a value is written has a template here"),
    }
}

/// Returns the notes about building a program and what it needs to be linked.
const fn product_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::SelectNewerCpu => MessageTemplate::new(NOTE_SELECT_NEWER_CPU),
        DiagnosticNoteKind::LinkPlanContext => MessageTemplate::new(NOTE_LINK_PLAN_CONTEXT),
        DiagnosticNoteKind::ExternalToolExitRequiresCorrection => {
            MessageTemplate::new(NOTE_EXTERNAL_TOOL_EXIT_REQUIRES_CORRECTION)
        }
        DiagnosticNoteKind::RuntimeArtifactMustBeUsable => MessageTemplate::new(NOTE_RUNTIME_ARTIFACT_MUST_BE_USABLE),
        DiagnosticNoteKind::ExecutableEntrypointRequired => MessageTemplate::new(NOTE_EXECUTABLE_ENTRYPOINT_REQUIRED),
        DiagnosticNoteKind::EntrypointDirectiveRequiresExecutableProduct => {
            MessageTemplate::new(NOTE_ENTRYPOINT_DIRECTIVE_REQUIRES_EXECUTABLE_PRODUCT)
        }
        DiagnosticNoteKind::DocumentFailureLocation => MessageTemplate::new(&[
            MessageTemplatePart::Text("the document parser reported line "),
            MessageTemplatePart::Arg(DiagnosticArgName::DocumentLine),
            MessageTemplatePart::Text(", column "),
            MessageTemplatePart::Arg(DiagnosticArgName::DocumentColumn),
        ]),
        DiagnosticNoteKind::RebuildRetainedProduct => MessageTemplate::new(&[MessageTemplatePart::Text(
            "build the selected product again before requesting a no-build run",
        )]),
        DiagnosticNoteKind::CopyLlvmLibraryToCompiler => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The compiler loads LLVM from `LLVM-C.dll`. Copy that file from the `bin` folder of the LLVM installation that `brayc` was built with to the folder that contains `brayc.exe`.",
        )]),
        _ => panic!("only a note about a product has a template here"),
    }
}

/// Returns the notes about source files and where they come from.
const fn source_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::SourceFileMustBeReadable => MessageTemplate::new(NOTE_SOURCE_FILE_MUST_BE_READABLE),
        DiagnosticNoteKind::SourceMustBeUtf8 => MessageTemplate::new(NOTE_SOURCE_MUST_BE_UTF8),
        DiagnosticNoteKind::SourceMustMatchFormatterOutput => {
            MessageTemplate::new(NOTE_SOURCE_MUST_MATCH_FORMATTER_OUTPUT)
        }
        DiagnosticNoteKind::SourceIdsAreCompact => MessageTemplate::new(NOTE_SOURCE_IDS_ARE_COMPACT),
        DiagnosticNoteKind::SourceTextOffsetsAreCompact => MessageTemplate::new(NOTE_SOURCE_TEXT_OFFSETS_ARE_COMPACT),
        DiagnosticNoteKind::SourceInputRequired => MessageTemplate::new(NOTE_SOURCE_INPUT_REQUIRED),
        DiagnosticNoteKind::SourceInputNeedsStableIdentity => {
            MessageTemplate::new(NOTE_SOURCE_INPUT_NEEDS_STABLE_IDENTITY)
        }
        _ => panic!("only a note about a source file has a template here"),
    }
}

/// Returns the notes about patterns.
const fn pattern_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::RefutablePatternRequiresConditionalContext => {
            MessageTemplate::new(NOTE_REFUTABLE_PATTERN_REQUIRES_CONDITIONAL_CONTEXT)
        }
        DiagnosticNoteKind::PatternTestMustNotBind => MessageTemplate::new(NOTE_PATTERN_TEST_MUST_NOT_BIND),
        DiagnosticNoteKind::MatchPayloadFieldsByName => MessageTemplate::new(NOTE_MATCH_PAYLOAD_FIELDS_BY_NAME),
        DiagnosticNoteKind::MatchPresentValue => MessageTemplate::new(NOTE_MATCH_PRESENT_VALUE),
        _ => panic!("only a note about a pattern has a template here"),
    }
}

/// Returns the notes about what an expression covers and where its value goes.
const fn expression_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::SeparateStarFromTargetSelection => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Put a space between `.*` and the operator after it, as in `x.* ** 2` to raise the target to a power.",
        )]),
        DiagnosticNoteKind::TargetSelectionNeedsIndirection => MessageTemplate::new(&[MessageTemplatePart::Text(
            "`.*` names the target of a borrow, a box or a `DataPointer<T>`. Remove it to use the value itself, or select the field that holds the pointer, as in `p.address.*`.",
        )]),
        DiagnosticNoteKind::ExplicitDiscardAcknowledgesResult => MessageTemplate::new(&[MessageTemplatePart::Text(
            "use `_ = expression;` to acknowledge an intentionally unused result",
        )]),
        DiagnosticNoteKind::YieldBelongsToRegion => MessageTemplate::new(NOTE_YIELD_BELONGS_TO_REGION),
        DiagnosticNoteKind::LoopControlBelongsToLoop => MessageTemplate::new(NOTE_LOOP_CONTROL_BELONGS_TO_LOOP),
        DiagnosticNoteKind::KeywordCoversWholeExpression => MessageTemplate::new(NOTE_KEYWORD_COVERS_WHOLE_EXPRESSION),
        DiagnosticNoteKind::PanicRequiresOneMessage => MessageTemplate::new(NOTE_PANIC_REQUIRES_ONE_MESSAGE),
        DiagnosticNoteKind::PanicMessageRequiresPositionalArgument => {
            MessageTemplate::new(NOTE_PANIC_MESSAGE_REQUIRES_POSITIONAL_ARGUMENT)
        }
        DiagnosticNoteKind::PropagationBoundaryMustMatch => MessageTemplate::new(NOTE_PROPAGATION_BOUNDARY_MUST_MATCH),
        DiagnosticNoteKind::PropagateNullableValue => MessageTemplate::new(NOTE_PROPAGATE_NULLABLE_VALUE),
        DiagnosticNoteKind::PropagateResult => MessageTemplate::new(NOTE_PROPAGATE_RESULT),
        DiagnosticNoteKind::ConvertNumberByRule => MessageTemplate::new(&[MessageTemplatePart::Text(
            "`as` converts a number only when every value of its type fits. `core.convert` returns an error for an integer that doesn't fit, and every number has the methods `round_to`, `truncate_to`, `saturate_to` and `wrap_to`.",
        )]),
        DiagnosticNoteKind::ConstructFromFields => MessageTemplate::new(&[MessageTemplatePart::Text(
            "write the values of the fields in braces after the name of the type, as in `Point { x = 1, y = 2 }`, or call a constructor with a name.",
        )]),
        DiagnosticNoteKind::ConstructVariant => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a value of a union is one of its variants. Name the variant, as in `Shape.Circle(radius = 2)`.",
        )]),
        DiagnosticNoteKind::DereferenceCallable => MessageTemplate::new(&[MessageTemplatePart::Text(
            "the callable is behind a borrow or in a box. Write `.*` before the arguments, as in `action.*(1)`.",
        )]),
        _ => panic!("only a note about an expression has a template here"),
    }
}

/// Returns the notes about what a directive can contain.
const fn directive_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::CallableAbiDirectiveMustNameSupportedAbi => {
            MessageTemplate::new(NOTE_CALLABLE_ABI_DIRECTIVE_MUST_NAME_SUPPORTED_ABI)
        }
        DiagnosticNoteKind::DirectiveArgumentMustHaveCompleteForm => {
            MessageTemplate::new(NOTE_DIRECTIVE_ARGUMENT_MUST_HAVE_COMPLETE_FORM)
        }
        DiagnosticNoteKind::UseTargetPropertiesInGate => MessageTemplate::new(NOTE_USE_TARGET_PROPERTIES_IN_GATE),
        DiagnosticNoteKind::WriteOneConditionInGate => MessageTemplate::new(NOTE_WRITE_ONE_CONDITION_IN_GATE),
        _ => panic!("only a note about directives has a template here"),
    }
}

/// Returns the notes about module headers and what a module imports.
const fn module_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::ModuleDependencyRequiresUsing => {
            MessageTemplate::new(NOTE_MODULE_DEPENDENCY_REQUIRES_USING)
        }
        DiagnosticNoteKind::RemoveUnusedUsing => MessageTemplate::new(NOTE_REMOVE_UNUSED_USING),
        DiagnosticNoteKind::DiscardUnreadVariable => MessageTemplate::new(NOTE_DISCARD_UNREAD_VARIABLE),
        DiagnosticNoteKind::RemoveUnreadStore => MessageTemplate::new(NOTE_REMOVE_UNREAD_STORE),
        DiagnosticNoteKind::ImportImplementation => MessageTemplate::new(NOTE_IMPORT_IMPLEMENTATION),
        DiagnosticNoteKind::StandardLibraryDependencyRequired => {
            MessageTemplate::new(NOTE_STANDARD_LIBRARY_DEPENDENCY_REQUIRED)
        }
        DiagnosticNoteKind::AddTrustedToModule => MessageTemplate::new(&[MessageTemplatePart::Text(
            "add `trusted` to every header of this module",
        )]),
        DiagnosticNoteKind::AddTrustedForInternalUse => MessageTemplate::new(&[MessageTemplatePart::Text(
            "use a public declaration, or add `trusted` to every header of this module",
        )]),
        DiagnosticNoteKind::RemoveTrustedFromModule => MessageTemplate::new(&[MessageTemplatePart::Text(
            "mark the declaration that needs a trusted capability with `trusted`, or remove `trusted` from every header of this module",
        )]),
        DiagnosticNoteKind::AcceptTrustedCode => MessageTemplate::new(&[MessageTemplatePart::Text(
            "if you trust this package, add `\"trusted\": true` to its entry in `bray-workspace.json`, or pass `--accept-trusted-code` to `brayc`",
        )]),
        DiagnosticNoteKind::AcceptUnofficialToolchain => MessageTemplate::new(&[MessageTemplatePart::Text(
            "if you trust where the standard library and the runtime come from, pass `--accept-unofficial-toolchain`",
        )]),
        DiagnosticNoteKind::ReinstallToolchain => MessageTemplate::new(&[MessageTemplatePart::Text(
            "install this version of Bray again to restore the official files",
        )]),
        DiagnosticNoteKind::UnofficialToolchainIsTrusted => MessageTemplate::new(&[MessageTemplatePart::Text(
            "they can run any code in the program, so use them only if you trust where they come from",
        )]),
        DiagnosticNoteKind::RemoveTrustedFromPackageEntry => MessageTemplate::new(&[MessageTemplatePart::Text(
            "remove `\"trusted\": true` from the entry of this package",
        )]),
        DiagnosticNoteKind::NameBelongsOutsideFile => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The language, a module or an imported declaration already has this name, and a new declaration can't hide it. Choose another name.",
        )]),
        DiagnosticNoteKind::NameByFullPath => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The language, this module or an imported declaration also has this name. Write the full path of the declaration that you mean, such as `app.shapes.Range`, or rename your own.",
        )]),
        DiagnosticNoteKind::SimilarName => MessageTemplate::new(&[
            MessageTemplatePart::Text("A similar name exists: "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text("."),
        ]),
        DiagnosticNoteKind::BraySpelling => MessageTemplate::new(&[
            MessageTemplatePart::Text("Bray writes this as "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text("."),
        ]),
        DiagnosticNoteKind::NameVariantByUnion => MessageTemplate::new(&[
            MessageTemplatePart::Text("Write "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(
                ". A variant can stand without its union only where the type around it already says which union it is.",
            ),
        ]),
        DiagnosticNoteKind::ReadMemberWithoutCall => MessageTemplate::new(&[MessageTemplatePart::Text(
            "This member is a value and not a function, so leave out the parentheses.",
        )]),
        DiagnosticNoteKind::FindElementByMember => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Values of this type have no elements that an index finds. A map has `get(...)` and `insert(...)`, and `as_bytes()` gives the bytes of a text, which an index can find.",
        )]),
        DiagnosticNoteKind::TypeWithoutMember => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
            MessageTemplatePart::Text(" has the type "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
        ]),
        DiagnosticNoteKind::TypeParameterWithoutMember => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(
                " stands for many types, so a value of it only has the members that a `with(...)` clause promises. Ask for a trait that has this member, as in `with(T: Trait)`.",
            ),
        ]),
        DiagnosticNoteKind::AskForTraitWithMember => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(
                " stands for many types, so a value of it only has the members that a `with(...)` clause promises. This trait has the member: ",
            ),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
        ]),
        DiagnosticNoteKind::TakePresentValue => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::TokenText),
            MessageTemplatePart::Text(
                " may hold nothing. Take its value out first, as in `if let ?value = …`, or write `?.` instead of `.` to get nothing where it holds nothing.",
            ),
        ]),
        DiagnosticNoteKind::TypeWithoutEnter => MessageTemplate::new(&[
            MessageTemplatePart::Text("`with` uses the `enter` and `exit` of a type, and "),
            MessageTemplatePart::Arg(DiagnosticArgName::ActualType),
            MessageTemplatePart::Text(" has none"),
        ]),
        DiagnosticNoteKind::WriteFullPath => MessageTemplate::new(&[
            MessageTemplatePart::Text("Write "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(
                ". Names of another module keep their full path, also after its `using` declaration.",
            ),
        ]),
        _ => panic!("only a note about modules has a template here"),
    }
}

/// Returns the notes about what a body promises about its execution and its result.
const fn promise_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::ShrinkRecursiveArgument => MessageTemplate::new(NOTE_SHRINK_RECURSIVE_ARGUMENT),
        DiagnosticNoteKind::BoundLoopCounter => MessageTemplate::new(NOTE_BOUND_LOOP_COUNTER),
        DiagnosticNoteKind::CheckBeforePanickingOperation => {
            MessageTemplate::new(NOTE_CHECK_BEFORE_PANICKING_OPERATION)
        }
        DiagnosticNoteKind::CompareIndexWithLength => MessageTemplate::new(NOTE_COMPARE_INDEX_WITH_LENGTH),
        DiagnosticNoteKind::CallPromisingDeclaration => MessageTemplate::new(NOTE_CALL_PROMISING_DECLARATION),
        DiagnosticNoteKind::ReturnOnPromisedPaths => MessageTemplate::new(NOTE_RETURN_ON_PROMISED_PATHS),
        DiagnosticNoteKind::ChangeLocalCopy => MessageTemplate::new(NOTE_CHANGE_LOCAL_COPY),
        DiagnosticNoteKind::EstablishPostcondition => MessageTemplate::new(NOTE_ESTABLISH_POSTCONDITION),
        DiagnosticNoteKind::PromiseWhatTraitPromises => MessageTemplate::new(NOTE_PROMISE_WHAT_TRAIT_PROMISES),
        DiagnosticNoteKind::RemoveAssertionUnderTotal => MessageTemplate::new(NOTE_REMOVE_ASSERTION_UNDER_TOTAL),
        DiagnosticNoteKind::RemoveUncheckableAssertion => MessageTemplate::new(NOTE_REMOVE_UNCHECKABLE_ASSERTION),
        _ => panic!("only a note about a promise has a template here"),
    }
}

/// Returns the notes about types, their arguments and their conditions.
const fn type_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::GenericArgumentCountMustMatch => {
            MessageTemplate::new(NOTE_GENERIC_ARGUMENT_COUNT_MUST_MATCH)
        }
        DiagnosticNoteKind::GenericApplicationRequiresDeclaredName => {
            MessageTemplate::new(NOTE_GENERIC_APPLICATION_REQUIRES_DECLARED_NAME)
        }
        DiagnosticNoteKind::GenericArgumentRequiresConstant => {
            MessageTemplate::new(NOTE_GENERIC_ARGUMENT_REQUIRES_CONSTANT)
        }
        DiagnosticNoteKind::MoveConditionToType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "state the condition on the type, or move `destruct` and `finalize` to an implementation without a `with` clause",
        )]),
        DiagnosticNoteKind::ContainSameOrSmallerTypes => MessageTemplate::new(NOTE_CONTAIN_SAME_OR_SMALLER_TYPES),
        DiagnosticNoteKind::TypeLayoutDirectiveForms => MessageTemplate::new(NOTE_TYPE_LAYOUT_DIRECTIVE_FORMS),
        DiagnosticNoteKind::UnionTagDirectiveForms => MessageTemplate::new(NOTE_UNION_TAG_DIRECTIVE_FORMS),
        DiagnosticNoteKind::StoredTypeRequiresIndirection => {
            MessageTemplate::new(NOTE_STORED_TYPE_REQUIRES_INDIRECTION)
        }
        DiagnosticNoteKind::StateConditionForTypeParameters => {
            MessageTemplate::new(NOTE_STATE_CONDITION_FOR_TYPE_PARAMETERS)
        }
        DiagnosticNoteKind::CallNeedsTypeCondition => MessageTemplate::new(NOTE_CALL_NEEDS_TYPE_CONDITION),
        DiagnosticNoteKind::WriteGenericArguments => MessageTemplate::new(NOTE_WRITE_GENERIC_ARGUMENTS),
        DiagnosticNoteKind::ChangeFieldTypeOrStateCondition => {
            MessageTemplate::new(NOTE_CHANGE_FIELD_TYPE_OR_STATE_CONDITION)
        }
        DiagnosticNoteKind::NameUnmetTypeConstraint => MessageTemplate::new(NOTE_NAME_UNMET_TYPE_CONSTRAINT),
        DiagnosticNoteKind::MeetTypeConstraints => MessageTemplate::new(NOTE_MEET_TYPE_CONSTRAINTS),
        DiagnosticNoteKind::StoreRecursiveFieldIndirectly => {
            MessageTemplate::new(NOTE_STORE_RECURSIVE_FIELD_INDIRECTLY)
        }
        _ => panic!("only a note about types has a template here"),
    }
}

/// Returns how Bray writes a form that other languages have.
const fn foreign_form_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    let parts: &[MessageTemplatePart] = match kind {
        DiagnosticNoteKind::WriteLet => &[MessageTemplatePart::Text(
            "Write `let` before the name of a new variable, as in `let count = 0;`.",
        )],
        DiagnosticNoteKind::ReturnError => &[MessageTemplatePart::Text(
            "An error is a result like any other. Give the function a result type such as `Result<i32, string>` and write `return Error(\"too long\");`.",
        )],
        DiagnosticNoteKind::EndWithScope => &[MessageTemplatePart::Text(
            "A value ends itself at the end of its block, in its `destruct()`. So a file closes without a call.",
        )],
        DiagnosticNoteKind::LoopWithBreak => &[MessageTemplatePart::Text(
            "Write `loop { }` and leave it with `if done { break; }`.",
        )],
        DiagnosticNoteKind::LoopWhileNot => &[MessageTemplatePart::Text(
            "Write `while` with the opposite condition, as in `while !done { }`.",
        )],
        DiagnosticNoteKind::MarkTrustedCall => &[MessageTemplatePart::Text(
            "Bray has no block for trusted code. Write `trusted` before each call that needs it, as in `trusted read(address)`.",
        )],
        DiagnosticNoteKind::ParenthesizeAssertion => &[MessageTemplatePart::Text(
            "Write the condition in parentheses, as in `assert(count == 1);`.",
        )],
        DiagnosticNoteKind::WriteBodyInBraces => &[MessageTemplatePart::Text(
            "A body always stands in braces, as in `if ready { return; }`.",
        )],
        DiagnosticNoteKind::WriteListFromArray => &[MessageTemplatePart::Text(
            "Make a list from an array, as in `std.collection.List<i32>.from([1, 2, 3])`.",
        )],
        DiagnosticNoteKind::WriteElseIf => &[MessageTemplatePart::Text(
            "Write another condition as `else if`.",
        )],
        DiagnosticNoteKind::WriteStepByOne => &[MessageTemplatePart::Text(
            "Add one with `count += 1` and subtract one with `count -= 1`.",
        )],
        DiagnosticNoteKind::WriteRangeBeforeEnd => &[MessageTemplatePart::Text(
            "A range ends before its second value, so `1..4` holds 1, 2 and 3.",
        )],
        DiagnosticNoteKind::WriteConditionalValue => &[MessageTemplatePart::Text(
            "Choose between two values with `if ready { yield 1; } else { yield 2; }`.",
        )],
        DiagnosticNoteKind::WriteLambda => &[MessageTemplatePart::Text(
            "Write a function without a name as `lambda(pos value: i32) -> i32 { return value + 1; }`.",
        )],
        DiagnosticNoteKind::WriteMatchArms => &[MessageTemplatePart::Text(
            "Write each arm of a `match` with `case` and a block, as in `case 1 { yield 5; }`. The last one can be `case _ { yield 6; }` for every other value.",
        )],
        DiagnosticNoteKind::WriteRangeLoop => &[MessageTemplatePart::Text(
            "Count with a range, as in `for position in 0..10 { }`.",
        )],
        DiagnosticNoteKind::WriteLoopPattern => &[MessageTemplatePart::Text(
            "Write both names in parentheses, as in `for (position, item) in items.iterate().enumerate() { }`. The method `enumerate` needs `using std.iteration;`.",
        )],
        DiagnosticNoteKind::WriteNameBeforeType => &[MessageTemplatePart::Text(
            "Write the name first, then `:` and the type, as in `age: i32`.",
        )],
        DiagnosticNoteKind::WriteTypeOfName => &[MessageTemplatePart::Text(
            "Write the type after the name, as in `age: i32`. Only `let` can leave it out.",
        )],
        DiagnosticNoteKind::UseSelfWithoutParameter => &[MessageTemplatePart::Text(
            "A method has `self` without naming it as a parameter. Write `mut func` for one that changes the value and `consume func` for one that takes it.",
        )],
        DiagnosticNoteKind::CallWithoutExclamationMark => &[MessageTemplatePart::Text(
            "A call has no `!` after the name.",
        )],
        DiagnosticNoteKind::UnwrapNullable => &[MessageTemplatePart::Text(
            "Take the value out of a nullable with a pattern, as in `if let ?present = value { }`.",
        )],
        DiagnosticNoteKind::ConstructWithoutNew => &[MessageTemplatePart::Text(
            "Leave out `new`. Write `Dog(3)` to call a constructor or `Dog { age = 3 }` to give the fields.",
        )],
        DiagnosticNoteKind::GuardPatternRange => &[MessageTemplatePart::Text(
            "A pattern has no ranges. Compare the value in a guard, as in `case number when number >= 1 && number < 3 { }`.",
        )],
        DiagnosticNoteKind::WriteArrayType => &[MessageTemplatePart::Text(
            "Write the type of an array as `[i32; 4]` and the type of a slice as `[i32]`. A `std.collection.List<i32>` can grow.",
        )],
        DiagnosticNoteKind::WriteTraitInParentheses => &[MessageTemplatePart::Text(
            "Write the type first and the trait in parentheses, as in `impl Dog(Speaks) { }`.",
        )],
        _ => panic!("only a note about a form of another language has a text here"),
    };

    MessageTemplate::new(parts)
}

/// Returns the notes about comparisons.
const fn comparison_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::ParenthesizeComparison => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A `<` starts a generic argument list when its matching `>` is followed by a token such as `(`. If it compares values, put the comparison in parentheses, as in `(a < b) || c > (d)`.",
        )]),
        DiagnosticNoteKind::ComparePresentValue => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A plain value on the right adapts to the nullable type only through a copy, and this type can't be copied. Compare the present value instead, as in `if let ?present = first && present == other`.",
        )]),
        DiagnosticNoteKind::CompareWhatViewOrCallableGives => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Trait views and callables have no equality or order. Compare a value that they give access to instead, such as the result of a method or a call.",
        )]),
        DiagnosticNoteKind::MeetTraitRefinement => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The type implements the trait that the refinement refines, but nothing here promises what the refinement states. For example, `TotalOrder` asks for a `compare` that returns `Ordering` rather than `Ordering?`. Use a type whose implementation promises it. For a type parameter, require the refinement in the `with(...)` clause.",
        )]),
        DiagnosticNoteKind::RequirePresentTraitResult => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The trait lets this member return no value. Handle that case, or ask for a trait refinement that promises a value, in the `with(...)` clause or in the type of the view. For example, `TotalOrder` promises that `compare` returns `Ordering`.",
        )]),
        _ => panic!("only a note about comparisons has a template here"),
    }
}

/// Returns the notes about traits and their implementations.
const fn implementation_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::NameTraitArguments => MessageTemplate::new(&[MessageTemplatePart::Text(
            "the type of the receiver doesn't determine a parameter that appears only in the implemented trait. Name the trait with its arguments, as in `value(Trait<Argument>).member()`. An unknown name in the header of an implementation also becomes a parameter, so check its spelling",
        )]),
        DiagnosticNoteKind::IterateOverBorrowedValue => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this name holds a borrow, and a loop borrows what a name holds. Reach the value behind the borrow with `.*`",
        )]),
        DiagnosticNoteKind::StoreValueBeforeLoop => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a loop consumes a value that has no name, and a loop can only borrow a value of this type. Store the value in a variable first, and loop over the variable",
        )]),
        DiagnosticNoteKind::MoveIterationSource => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a loop borrows a value that has a name, and a loop can only consume a value of this type. Write `move` before the source",
        )]),
        DiagnosticNoteKind::TakeTraitFromParts => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Name the trait in `@parts(...)` above the declaration of your type when all of its parts have the trait. Otherwise write an implementation of it.",
        )]),
        DiagnosticNoteKind::JoinTextsWithTemplate => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Put the values into a template literal to join them, as in `f\"{first}{second}\".to_string()`.",
        )]),
        DiagnosticNoteKind::UsePresentValue => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The value can be absent. Use the present one, as in `if let ?present = value { ... }`.",
        )]),
        DiagnosticNoteKind::AwaitFuture => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Write `await` before the call to get its result. Without it the call hasn't started yet.",
        )]),
        DiagnosticNoteKind::HandleResult => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The value can be an error. Write `try` before it to pass the error on, or handle both cases with `match`.",
        )]),
        DiagnosticNoteKind::ParenthesizeTriedValue => MessageTemplate::new(&[MessageTemplatePart::Text(
            "`try` applies to the whole expression after it. Write parentheses around it and the value that can be an \
             error, as in `(try value) == other`.",
        )]),
        DiagnosticNoteKind::GiveResult => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Write `Ok(value)` for a success or `Error(value)` for an error.",
        )]),
        DiagnosticNoteKind::FormatValue => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Put the value into a template literal to get its text, as in `f\"{value}\".to_string()`.",
        )]),
        DiagnosticNoteKind::CompareNumber => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A number is neither true nor false. Compare it, as in `count != 0`.",
        )]),
        DiagnosticNoteKind::ParseNumber => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Read the number with `parse`, as in `i32.parse(&text)`. It returns an error for a text that is no number.",
        )]),
        DiagnosticNoteKind::IterateOverCharacters => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Go through the characters of the text, as in `for character in text.characters()`.",
        )]),
        DiagnosticNoteKind::DeclareResultType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Only a function with a result type returns a value. Write the type after the parameters, as in `func size() -> usize`.",
        )]),
        DiagnosticNoteKind::ImplementLackedTrait => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Implement the trait for this type. An implementation with a `with(...)` clause only counts where its conditions hold.",
        )]),
        DiagnosticNoteKind::ConstrainTypeParameter => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Ask for the trait in the `with(...)` clause of this function, or of the declaration around it.",
        )]),
        DiagnosticNoteKind::ImplementForSatisfyingTypes => MessageTemplate::new(NOTE_IMPLEMENT_FOR_SATISFYING_TYPES),
        DiagnosticNoteKind::MeetTraitConstraints => MessageTemplate::new(NOTE_MEET_TRAIT_CONSTRAINTS),
        DiagnosticNoteKind::ConstrainRefinedTrait => MessageTemplate::new(NOTE_CONSTRAIN_REFINED_TRAIT),
        DiagnosticNoteKind::MeetMemberImplementation => MessageTemplate::new(NOTE_MEET_MEMBER_IMPLEMENTATION),
        DiagnosticNoteKind::SeparateOverlappingImplementations => {
            MessageTemplate::new(NOTE_SEPARATE_OVERLAPPING_IMPLEMENTATIONS)
        }
        DiagnosticNoteKind::AddBehaviorOutsideType => MessageTemplate::new(NOTE_ADD_BEHAVIOR_OUTSIDE_TYPE),
        DiagnosticNoteKind::GroupImplementationOverloads => MessageTemplate::new(NOTE_GROUP_IMPLEMENTATION_OVERLOADS),
        DiagnosticNoteKind::ListMatchingImplementations => MessageTemplate::new(NOTE_LIST_MATCHING_IMPLEMENTATIONS),
        DiagnosticNoteKind::ListInOneOverloadFamily => MessageTemplate::new(NOTE_LIST_IN_ONE_OVERLOAD_FAMILY),
        DiagnosticNoteKind::DistinguishOverloadArms => MessageTemplate::new(NOTE_DISTINGUISH_OVERLOAD_ARMS),
        DiagnosticNoteKind::ImplementFiniteIterator => MessageTemplate::new(NOTE_IMPLEMENT_FINITE_ITERATOR),
        DiagnosticNoteKind::NeedTraitForSmallerTypes => MessageTemplate::new(NOTE_NEED_TRAIT_FOR_SMALLER_TYPES),
        DiagnosticNoteKind::ImplementRefinedTrait => MessageTemplate::new(NOTE_IMPLEMENT_REFINED_TRAIT),
        DiagnosticNoteKind::RefineTraitItself => MessageTemplate::new(NOTE_REFINE_TRAIT_ITSELF),
        DiagnosticNoteKind::DeclareCopyableParts => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Write `@parts(Copyable)` above the declaration of your struct or union. It can be copied when all of its parts can.",
        )]),
        DiagnosticNoteKind::ImplementTraitNotFromParts => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Write an implementation of the trait for your type, and remove the trait from the directive.",
        )]),
        DiagnosticNoteKind::NamePartsTraitOnce => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Name only one of them. A refinement such as `TotalOrder` includes the trait that it refines.",
        )]),
        DiagnosticNoteKind::UsePartsInMarkedImplementation => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Use it as the source of a `for` loop or of an `each` that builds a value, directly in a function of an implementation that starts with `@parts`.",
        )]),
        DiagnosticNoteKind::SeparatePartsLoops => {
            MessageTemplate::new(&[MessageTemplatePart::Text("Use one loop after the other.")])
        }
        DiagnosticNoteKind::ConstructFromParts => MessageTemplate::new(&[MessageTemplatePart::Text(
            "In an implementation that starts with `@parts`, write `T { each part in parts self { ... } }`, where `T` is the type that the implementation is for.",
        )]),
        DiagnosticNoteKind::ImplementForTypeParameter => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Write a name such as `T` that stands for every type, or remove `@parts`.",
        )]),
        DiagnosticNoteKind::KeepPartInLoop => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Each part has its own type, so use it only in the body of its loop.",
        )]),
        DiagnosticNoteKind::ImplementTraitForPart => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Implement the trait for the type of this part. Or remove the trait from the directive, and write an implementation for the whole type.",
        )]),
        DiagnosticNoteKind::ChooseTraitSource => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The type already gets this trait from its parts. Remove this implementation, or remove the trait from `@parts(...)`.",
        )]),
        DiagnosticNoteKind::UseStructForTuple => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Structs and unions can get this member from their parts, because its code constructs a value with the name of its type. A tuple has no such name. Use a struct instead.",
        )]),
        DiagnosticNoteKind::LeaveOutPartTrait => MessageTemplate::new(&[
            MessageTemplatePart::Text("An implementation for other types already covers this one. Leave "),
            MessageTemplatePart::Arg(DiagnosticArgName::ExpectedType),
            MessageTemplatePart::Text(" out of `@parts(...)`."),
        ]),
        DiagnosticNoteKind::UseTypeDirective => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A struct or union takes `@layout(...)` and `@parts(...)`. With `@parts(Copyable)` its values can be copied.",
        )]),
        DiagnosticNoteKind::UseBuiltInImplementation => MessageTemplate::new(NOTE_USE_BUILT_IN_IMPLEMENTATION),
        DiagnosticNoteKind::ImplementConversion => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a type gets a conversion through an implementation of `ConvertTo`, or of `CheckedConvertTo` when it can fail",
        )]),
        _ => panic!("only a note about implementations has a template here"),
    }
}

/// Returns the notes about the characters and tokens of source text.
const fn lexical_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::CharacterNotAccepted => MessageTemplate::new(NOTE_CHARACTER_NOT_ACCEPTED),
        DiagnosticNoteKind::BomOnlyAllowedAtStart => MessageTemplate::new(NOTE_BOM_ONLY_ALLOWED_AT_START),
        DiagnosticNoteKind::LineBreaksMustBeLfOrCrlf => MessageTemplate::new(NOTE_LINE_BREAKS_MUST_BE_LF_OR_CRLF),
        DiagnosticNoteKind::IdentifiersMustBeAscii => MessageTemplate::new(NOTE_IDENTIFIERS_MUST_BE_ASCII),
        DiagnosticNoteKind::IdentifierSpellingMustBeValid => {
            MessageTemplate::new(NOTE_IDENTIFIER_SPELLING_MUST_BE_VALID)
        }
        DiagnosticNoteKind::OnlyImaginaryNumericSuffix => MessageTemplate::new(NOTE_ONLY_IMAGINARY_NUMERIC_SUFFIX),
        DiagnosticNoteKind::CharacterLiteralMustContainOneScalar => {
            MessageTemplate::new(NOTE_CHARACTER_LITERAL_MUST_CONTAIN_ONE_SCALAR)
        }
        DiagnosticNoteKind::CharacterLiteralNeedsTerminator => {
            MessageTemplate::new(NOTE_CHARACTER_LITERAL_NEEDS_TERMINATOR)
        }
        DiagnosticNoteKind::StringLiteralNeedsTerminator => MessageTemplate::new(NOTE_STRING_LITERAL_NEEDS_TERMINATOR),
        DiagnosticNoteKind::FollowMultilineStringLayout => MessageTemplate::new(NOTE_FOLLOW_MULTILINE_STRING_LAYOUT),
        DiagnosticNoteKind::EscapeTemplateBraces => MessageTemplate::new(NOTE_ESCAPE_TEMPLATE_BRACES),
        DiagnosticNoteKind::EscapeMustBeKnown => MessageTemplate::new(NOTE_ESCAPE_MUST_BE_KNOWN),
        DiagnosticNoteKind::UnicodeEscapeMustBeScalar => MessageTemplate::new(NOTE_UNICODE_ESCAPE_MUST_BE_SCALAR),
        DiagnosticNoteKind::BlockCommentNeedsTerminator => MessageTemplate::new(NOTE_BLOCK_COMMENT_NEEDS_TERMINATOR),
        _ => panic!("only a note about source text has a template here"),
    }
}

/// Returns the notes about array generators.
const fn array_generator_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::ConstructArrayElementsIndividually => MessageTemplate::new(&[MessageTemplatePart::Text(
            "use an element-list array or an array generator to construct each non-copyable element separately",
        )]),
        DiagnosticNoteKind::ArrayGeneratorMustYieldOncePerElement => {
            MessageTemplate::new(NOTE_ARRAY_GENERATOR_MUST_YIELD_ONCE_PER_ELEMENT)
        }
        DiagnosticNoteKind::ArrayGeneratorMustNotBreak => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Remove the `break` and yield a value for each remaining element. To stop early, use a generator that doesn't fill an array.",
        )]),
        DiagnosticNoteKind::YieldOncePerPart => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Yield one value on every path through the body of `each`. A path that leaves the function can also yield none.",
        )]),
        DiagnosticNoteKind::PartsConstructionMustNotBreak => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Remove the `break`. Every part needs a value.",
        )]),
        DiagnosticNoteKind::ArrayGeneratorNeedsCountedSource => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Iterate over a range, an array or a slice with as many elements as the array. Another source works too when its cursor implements `FiniteIterator` with a `remaining` that returns `usize`.",
        )]),
        DiagnosticNoteKind::ArrayGeneratorSourceMustMatchLength => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Use a source with as many elements as the array, or establish the number before the generator. For an array of length `N`, `assert(count == N)` does that for the range `0..count` and `assert(values.length() == N)` for the slice `values`.",
        )]),
        _ => panic!("only a note about array generators has a template here"),
    }
}

/// Returns the notes about requirements that are not established.
const fn requirement_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::ExecutionRequirementEvidenceRequired => MessageTemplate::new(&[MessageTemplatePart::Text(
            "expose the execution condition in the enclosing callable's requirements, or prove a value branch that satisfies the condition",
        )]),
        DiagnosticNoteKind::StorageEvidenceRequired => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Equal values can lie in different places. Borrow the same place for both, call a function whose `ensures` states `same(...)` for them, or state this condition in the `requires` of the enclosing declaration.",
        )]),
        DiagnosticNoteKind::TrustedObligationEvidenceRequired => MessageTemplate::new(&[MessageTemplatePart::Text(
            "establish the condition with a live trusted producer, or expose the matching requirement in the enclosing declaration",
        )]),
        DiagnosticNoteKind::ReachedValueRequirement => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Memory that a value of this type leads to may have changed through a pointer. Establish the condition again before anything uses the value.",
        )]),
        DiagnosticNoteKind::StateEndOfRequirement => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Callers rely on the condition after the call. State in `ensures(...)` that it doesn't hold, with `!` before `trusted`, or establish it again before the body ends.",
        )]),
        DiagnosticNoteKind::LifecycleRequirementFromType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A finalizer or destructor can require only what its type requires of every value, so that a value can end wherever it exists. State this condition in the `requires(...)` of the type, or remove it.",
        )]),
        DiagnosticNoteKind::RequireConditionOfSubjectType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The trait requires this of every value, and nothing that the type requires proves it. State the condition in the `requires(...)` of the type, or implement the trait for another type.",
        )]),
        DiagnosticNoteKind::RequirementEvidenceRequired => MessageTemplate::new(&[MessageTemplatePart::Text(
            "establish the condition first, for example with a branch or an assertion, or require it in the enclosing declaration",
        )]),
        DiagnosticNoteKind::CompileTimeRequirementEvidenceRequired => {
            MessageTemplate::new(&[MessageTemplatePart::Text(
                "this body is evaluated at compile time, so it can't check a requirement, even an asserted one. Establish the condition first, for example with a branch, or require it in the enclosing declaration",
            )])
        }
        DiagnosticNoteKind::TrustedWitnessTransferRequired => MessageTemplate::new(&[MessageTemplatePart::Text(
            "borrow the value, or move its complete owner together with its dependencies",
        )]),
        DiagnosticNoteKind::StateEndInTrait => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A call through the trait member relies on the condition afterwards. State the same in the `ensures(...)` of the trait member, or keep the condition.",
        )]),
        DiagnosticNoteKind::FollowTraitRequirement => MessageTemplate::new(&[MessageTemplatePart::Text(
            "Remove the requirement, assert it with `requires(assert(...))`, or make it follow from the trait member's requirements.",
        )]),
        DiagnosticNoteKind::FalseAssertedCondition => MessageTemplate::new(&[
            MessageTemplatePart::Text("the asserted condition "),
            MessageTemplatePart::Arg(DiagnosticArgName::AssertedCondition),
            MessageTemplatePart::Text(" is false"),
        ]),
        _ => panic!("only a note about requirements has a template here"),
    }
}

/// Returns the notes about the clauses that say what a declaration keeps, writes and leaves alone.
const fn dependency_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::BorrowMentionedInput => MessageTemplate::new(NOTE_BORROW_MENTIONED_INPUT),
        DiagnosticNoteKind::EscapingStorageDependencyResolution => {
            MessageTemplate::new(NOTE_ESCAPING_STORAGE_DEPENDENCY_RESOLUTION)
        }
        DiagnosticNoteKind::LimitResultBorrows => MessageTemplate::new(NOTE_LIMIT_RESULT_BORROWS),
        DiagnosticNoteKind::LimitWrittenStorage => MessageTemplate::new(NOTE_LIMIT_WRITTEN_STORAGE),
        DiagnosticNoteKind::NameChangedStorage => MessageTemplate::new(NOTE_NAME_CHANGED_STORAGE),
        DiagnosticNoteKind::AllowUnlimitedCode => MessageTemplate::new(NOTE_ALLOW_UNLIMITED_CODE),
        DiagnosticNoteKind::RemoveOutsideWrite => MessageTemplate::new(NOTE_REMOVE_OUTSIDE_WRITE),
        DiagnosticNoteKind::BorrowEntryShared => MessageTemplate::new(NOTE_BORROW_ENTRY_SHARED),
        DiagnosticNoteKind::NameOwnedEntryValue => MessageTemplate::new(NOTE_NAME_OWNED_ENTRY_VALUE),
        DiagnosticNoteKind::ResultBorrowRequiresDeclaration => {
            MessageTemplate::new(NOTE_RESULT_BORROW_REQUIRES_DECLARATION)
        }
        DiagnosticNoteKind::StoredBorrowRequiresOwnedInput => {
            MessageTemplate::new(NOTE_STORED_BORROW_REQUIRES_OWNED_INPUT)
        }
        DiagnosticNoteKind::NameExternalInBorrows => MessageTemplate::new(NOTE_NAME_EXTERNAL_IN_BORROWS),
        DiagnosticNoteKind::ReturnExternalBorrow => MessageTemplate::new(NOTE_RETURN_EXTERNAL_BORROW),
        DiagnosticNoteKind::StoreValueWithoutBorrows => MessageTemplate::new(NOTE_STORE_VALUE_WITHOUT_BORROWS),
        DiagnosticNoteKind::StoreBorrowElsewhere => MessageTemplate::new(NOTE_STORE_BORROW_ELSEWHERE),
        DiagnosticNoteKind::PutBorrowedPartFirst => MessageTemplate::new(NOTE_PUT_BORROWED_PART_FIRST),
        DiagnosticNoteKind::StateSelfContainedOrOwnStorage => {
            MessageTemplate::new(NOTE_STATE_SELF_CONTAINED_OR_OWN_STORAGE)
        }
        DiagnosticNoteKind::StoreCopyOrOwnStorage => MessageTemplate::new(NOTE_STORE_COPY_OR_OWN_STORAGE),
        DiagnosticNoteKind::LimitCallableWrites => MessageTemplate::new(NOTE_LIMIT_CALLABLE_WRITES),
        DiagnosticNoteKind::StateEndInCallableType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The callable ends a condition from its `requires(...)`, and callers through this type would still rely on it. State the same in the `ensures(...)` of the callable type.",
        )]),
        DiagnosticNoteKind::ConvertCallableContract => MessageTemplate::new(NOTE_CONVERT_CALLABLE_CONTRACT),
        DiagnosticNoteKind::UseExpectedParameterName => MessageTemplate::new(&[
            MessageTemplatePart::Text(
                "The names of its parameters belong to the type of a function. Here the parameter ",
            ),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" has to have the name "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(". Rename it, or pass a lambda with that name that calls the function."),
        ]),
        DiagnosticNoteKind::KeepCallableTypeClauses => MessageTemplate::new(&[MessageTemplatePart::Text(
            "The two types differ only in their clauses. The function requires more, changes more or promises less than the expected type states. Use a function that keeps to these clauses, or change the clauses of the expected type.",
        )]),
        DiagnosticNoteKind::MakeStringOfTemplate => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A template literal keeps its text and values apart. Call `.to_string()` on it to make a `string`.",
        )]),
        DiagnosticNoteKind::UseSameImplementation => MessageTemplate::new(&[
            MessageTemplatePart::Text("a constraint of the type uses "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" for the value and "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
            MessageTemplatePart::Text(
                " here, and types with different implementations are different types. Use one implementation in both packages. A `using` declaration imports the one of the other package",
            ),
        ]),
        DiagnosticNoteKind::WriteMovedValueBack => MessageTemplate::new(NOTE_WRITE_MOVED_VALUE_BACK),
        DiagnosticNoteKind::PassIsolatedStorage => MessageTemplate::new(NOTE_PASS_ISOLATED_STORAGE),
        DiagnosticNoteKind::RequireStatedIsolation => MessageTemplate::new(NOTE_REQUIRE_STATED_ISOLATION),
        DiagnosticNoteKind::KeepIsolatedStorageUnreached => MessageTemplate::new(NOTE_KEEP_ISOLATED_STORAGE_UNREACHED),
        DiagnosticNoteKind::VouchInTrustedPostcondition => MessageTemplate::new(NOTE_VOUCH_IN_TRUSTED_POSTCONDITION),
        DiagnosticNoteKind::TakeDefaultSourceByBorrow => MessageTemplate::new(&[MessageTemplatePart::Text(
            "A default value runs before the function gets its arguments, so it can only read an argument that the function takes by value. Take the earlier parameter by borrow, with `&` or `&mut`, or remove the default and let callers pass this argument.",
        )]),
        _ => panic!("only a note about dependency clauses has a template here"),
    }
}

/// Returns the notes about statics.
const fn static_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::NameStaticInBorrows => MessageTemplate::new(&[
            MessageTemplatePart::Text("Name a borrow of the static "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(
                " in the `borrows(...)` clause of the declaration, as in `borrows(&COUNT)`. When this implements a trait member, the trait's declaration has to name it too. The clause also has to name everything else that the result depends on.",
            ),
        ]),
        DiagnosticNoteKind::ReturnStaticBorrow => MessageTemplate::new(&[
            MessageTemplatePart::Text(
                "A caller can't see that its storage leads to the static. Return the borrow instead and name the static ",
            ),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(" in the `borrows(...)` clause of the declaration."),
        ]),
        DiagnosticNoteKind::NameStaticContentsInBorrows => MessageTemplate::new(&[
            MessageTemplatePart::Text("Name the static "),
            MessageTemplatePart::Arg(DiagnosticArgName::ReferencedName),
            MessageTemplatePart::Text(
                " in the `borrows(...)` clause of the declaration, as in `borrows(COUNT)`. When this implements a trait member, the trait's declaration has to name it too. The clause also has to name everything else that the result depends on.",
            ),
        ]),
        DiagnosticNoteKind::BreakStaticCycle => MessageTemplate::new(NOTE_BREAK_STATIC_CYCLE),
        DiagnosticNoteKind::MarkStaticThreadLocal => MessageTemplate::new(NOTE_MARK_STATIC_THREAD_LOCAL),
        DiagnosticNoteKind::EndStaticAnywhere => MessageTemplate::new(NOTE_END_STATIC_ANYWHERE),
        DiagnosticNoteKind::GuardSelfContainedContent => MessageTemplate::new(NOTE_GUARD_SELF_CONTAINED_CONTENT),
        DiagnosticNoteKind::KeepMainThreadStateOwned => MessageTemplate::new(NOTE_KEEP_MAIN_THREAD_STATE_OWNED),
        DiagnosticNoteKind::ShareProductStatic => MessageTemplate::new(NOTE_SHARE_PRODUCT_STATIC),
        DiagnosticNoteKind::FixStaticSelfReferenceArguments => {
            MessageTemplate::new(NOTE_FIX_STATIC_SELF_REFERENCE_ARGUMENTS)
        }
        DiagnosticNoteKind::MeetStaticConstraints => MessageTemplate::new(NOTE_MEET_STATIC_CONSTRAINTS),
        _ => panic!("only a note about statics has a template here"),
    }
}

/// Returns the notes about constant evaluation.
const fn constant_note_template(kind: DiagnosticNoteKind) -> MessageTemplate {
    match kind {
        DiagnosticNoteKind::ConstantExpressionMustBeEvaluable => {
            MessageTemplate::new(NOTE_CONSTANT_EXPRESSION_MUST_BE_EVALUABLE)
        }
        DiagnosticNoteKind::ConstantReadsOnlyConstants => MessageTemplate::new(NOTE_CONSTANT_READS_ONLY_CONSTANTS),
        DiagnosticNoteKind::PassValueToLambda => MessageTemplate::new(NOTE_PASS_VALUE_TO_LAMBDA),
        DiagnosticNoteKind::ConstantDefaultMustBeEvaluable => {
            MessageTemplate::new(NOTE_CONSTANT_DEFAULT_MUST_BE_EVALUABLE)
        }
        DiagnosticNoteKind::ReduceConstantEvaluationWork => MessageTemplate::new(NOTE_REDUCE_CONSTANT_EVALUATION_WORK),
        DiagnosticNoteKind::ReplaceConstantRecursion => MessageTemplate::new(NOTE_REPLACE_CONSTANT_RECURSION),
        DiagnosticNoteKind::ConstantCallArgumentsMustSatisfyRequirements => {
            MessageTemplate::new(&[MessageTemplatePart::Text(
                "Pass values that meet the requirement. The call runs at compile time, so the requirement can't be checked while the program runs.",
            )])
        }
        DiagnosticNoteKind::BreakConstantCycle => MessageTemplate::new(NOTE_BREAK_CONSTANT_CYCLE),
        DiagnosticNoteKind::ConstantMustNotPanic => MessageTemplate::new(NOTE_CONSTANT_MUST_NOT_PANIC),
        DiagnosticNoteKind::ConstantOperationNeedsAcceptedOperands => {
            MessageTemplate::new(NOTE_CONSTANT_OPERATION_NEEDS_ACCEPTED_OPERANDS)
        }
        DiagnosticNoteKind::PredicateControlFlowRequiresConstHelper => {
            MessageTemplate::new(&[MessageTemplatePart::Text(
                "move this control flow into a const function and call it from the predicate",
            )])
        }
        _ => panic!("only a note about constant evaluation has a template here"),
    }
}

pub(crate) const fn related_location_heading_template() -> MessageTemplate {
    MessageTemplate::new(&[MessageTemplatePart::Text("related")])
}
