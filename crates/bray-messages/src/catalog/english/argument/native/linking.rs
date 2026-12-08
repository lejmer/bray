use super::super::source::format_english_quoted_text;
use bray_diagnostics::{DiagnosticLinkOptimizationReportProblem, DiagnosticLinkRequirement};

pub(super) fn format_english_native_link_input_failure(
    failure: &bray_diagnostics::DiagnosticNativeLinkInputFailure,
) -> String {
    use bray_diagnostics::DiagnosticNativeLinkInputFailure as Failure;

    match failure {
        Failure::InvalidRequirement {
            name,
            link_kind,
            provenance_kind,
            provenance_identity,
        } => {
            let provider = provenance_identity.as_ref().map_or_else(
                || english_link_provenance(*provenance_kind).to_owned(),
                |identity| format!("{} '{identity}'", english_link_provenance(*provenance_kind)),
            );

            format!(
                "native link requirement '{name}' for {} from {provider} is invalid",
                english_link_kind(*link_kind),
            )
        }
    }
}

const fn english_link_provenance(provenance: bray_diagnostics::DiagnosticLinkInputProvenanceKind) -> &'static str {
    use bray_diagnostics::DiagnosticLinkInputProvenanceKind as Provenance;

    match provenance {
        Provenance::Product => "the product",
        Provenance::Package => "package",
        Provenance::PlatformProvider => "platform provider",
        Provenance::TargetProfile => "the target profile",
        Provenance::Runtime => "runtime",
        Provenance::RuntimeDependency => "runtime dependency",
        Provenance::HostConfiguration => "the host configuration",
    }
}

const fn english_link_kind(kind: bray_diagnostics::DiagnosticNativeLinkKind) -> &'static str {
    use bray_diagnostics::DiagnosticNativeLinkKind as Kind;

    match kind {
        Kind::Dynamic => "dynamic linking",
        Kind::Static => "static linking",
        Kind::System => "system-library linking",
        Kind::Framework => "platform-framework linking",
    }
}

pub(crate) fn format_english_link_optimization_report_problem(
    problem: DiagnosticLinkOptimizationReportProblem,
) -> String {
    match problem {
        DiagnosticLinkOptimizationReportProblem::Missing => "the report was not produced".to_owned(),
        DiagnosticLinkOptimizationReportProblem::Inaccessible => "the report could not be read or removed".to_owned(),
        DiagnosticLinkOptimizationReportProblem::Malformed(kind) => format!(
            "its JSON or required fields are malformed: found {}",
            super::document::format_english_document_parse_kind(kind)
        ),
        DiagnosticLinkOptimizationReportProblem::UnsupportedFormat => "its format number is unsupported".to_owned(),
        DiagnosticLinkOptimizationReportProblem::ToolchainMismatch => {
            "its LLVM toolchain revision differs from the selected linker".to_owned()
        }
        DiagnosticLinkOptimizationReportProblem::DriverMismatch => {
            "its LLD driver flavor differs from the selected linker".to_owned()
        }
        DiagnosticLinkOptimizationReportProblem::InconsistentCacheOutcomes => {
            "its cache outcome counters contradict each other".to_owned()
        }
        DiagnosticLinkOptimizationReportProblem::MissingResourceMeasurement => {
            "its peak resident memory measurement is absent".to_owned()
        }
    }
}

pub(crate) fn format_english_link_requirement(requirement: &DiagnosticLinkRequirement) -> String {
    use DiagnosticLinkRequirement as Requirement;

    match requirement {
        Requirement::Target(triple) => format_english_quoted_text(triple.as_str()),
        Requirement::ProductExecutable => "executable product".to_owned(),
        Requirement::ProductSharedLibrary => "shared-library product".to_owned(),
        Requirement::ProductStaticLibrary => "static-library product".to_owned(),
        Requirement::InputRelocatableObject => "relocatable object".to_owned(),
        Requirement::InputBitcode => "bitcode".to_owned(),
        Requirement::InputArchive => "native archive".to_owned(),
        Requirement::InputStartupObject => "startup object".to_owned(),
        Requirement::InputTerminationObject => "termination object".to_owned(),
        Requirement::InputNativeLibrary => "native library".to_owned(),
        Requirement::InputFramework => "platform framework".to_owned(),
        Requirement::InputModeOrdinary => "ordinary archive treatment".to_owned(),
        Requirement::InputModeWholeArchive => "whole-archive treatment".to_owned(),
        Requirement::OutputExecutable => "executable output".to_owned(),
        Requirement::OutputSharedLibrary => "shared-library output".to_owned(),
        Requirement::OutputStaticLibrary => "static-library output".to_owned(),
        Requirement::OutputImportLibrary => "import-library output".to_owned(),
        Requirement::OutputDebugCompanion => "separate debug-information output".to_owned(),
        Requirement::OutputPlatformCompanion => "platform companion output".to_owned(),
        Requirement::SearchPathLibrary => "native-library search path".to_owned(),
        Requirement::SearchPathFramework => "platform-framework search path".to_owned(),
        Requirement::LinkModelDefault => "target-default linkage".to_owned(),
        Requirement::LinkModelStatic => "static linkage".to_owned(),
        Requirement::LinkModelDynamic => "dynamic linkage".to_owned(),
        Requirement::DeadStripPreserve => "preserve unreachable code".to_owned(),
        Requirement::DeadStripRemoveUnreachable => "remove unreachable code".to_owned(),
        Requirement::SectionGarbageCollectionPreserve => "preserve unreferenced sections".to_owned(),
        Requirement::SectionGarbageCollectionRemoveUnreferenced => "remove unreferenced sections".to_owned(),
        Requirement::DebugNone => "omit debug information".to_owned(),
        Requirement::DebugEmbedded => "embed debug information".to_owned(),
        Requirement::DebugCompanion => "emit separate debug information".to_owned(),
        Requirement::SubsystemConsole => "console subsystem".to_owned(),
        Requirement::SubsystemWindowed => "windowed subsystem".to_owned(),
        Requirement::SubsystemNative => "native subsystem".to_owned(),
        Requirement::SubsystemWasiCommand => "WASI command".to_owned(),
        Requirement::SubsystemWasiReactor => "WASI reactor".to_owned(),
        Requirement::SymbolEntryPoint => "explicit entry point".to_owned(),
        Requirement::SymbolExportedSymbols => "explicit exported-symbol set".to_owned(),
        Requirement::SymbolRetainedSymbols => "explicit retained-symbol set".to_owned(),
        Requirement::StartupNotApplicable => "no startup ownership".to_owned(),
        Requirement::StartupExplicitInputs => "explicit startup inputs".to_owned(),
        Requirement::StartupPlatformCompilerDriver => "platform compiler-driver startup".to_owned(),
        Requirement::RuntimeExplicitInput => "explicit runtime input".to_owned(),
        Requirement::OptimizationThinLto => "LLVM ThinLTO".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticNativeLinkInputFailure;

    use super::format_english_native_link_input_failure;

    #[test]
    fn native_link_input_failures_translate_machine_keys() {
        let requirement =
            format_english_native_link_input_failure(&DiagnosticNativeLinkInputFailure::InvalidRequirement {
                name: crate::test_support::snippet("ssl"),
                link_kind: bray_diagnostics::DiagnosticNativeLinkKind::Dynamic,
                provenance_kind: bray_diagnostics::DiagnosticLinkInputProvenanceKind::PlatformProvider,
                provenance_identity: Some(crate::test_support::name("system")),
            });

        assert!(requirement.contains("ssl"));
        assert!(requirement.contains("system"));
        assert!(!requirement.contains("platform_provider"));
    }
}
