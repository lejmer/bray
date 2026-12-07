use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticDocumentParseKind, DiagnosticId, DiagnosticIoErrorKind, DiagnosticKind,
    DiagnosticLinkOptimizationReportProblem, DiagnosticLinkerDriverIdentity, DiagnosticLinkerDriverKind,
    DiagnosticName, SeverityKind,
};

use crate::{LinkOptimizationReportProblem, LinkerDriverIdentity};

pub(super) fn diagnostic_driver_identity(driver: &LinkerDriverIdentity) -> DiagnosticLinkerDriverIdentity {
    let kind = match driver.kind() {
        crate::LinkerDriverKind::EmbeddedLld => DiagnosticLinkerDriverKind::EmbeddedLld,
        crate::LinkerDriverKind::ExternalLld => DiagnosticLinkerDriverKind::ExternalLld,
        crate::LinkerDriverKind::System => DiagnosticLinkerDriverKind::System,
        crate::LinkerDriverKind::Archiver => DiagnosticLinkerDriverKind::Archiver,
        crate::LinkerDriverKind::TargetSpecific => DiagnosticLinkerDriverKind::TargetSpecific,
    };

    let [name, capability_revision, toolchain_revision] = driver.diagnostic_parts();

    DiagnosticLinkerDriverIdentity::new(
        kind,
        DiagnosticName::of(&name),
        DiagnosticName::of(&capability_revision),
        DiagnosticName::of(&toolchain_revision),
    )
}

pub(super) fn optimization_report_diagnostic(problem: &LinkOptimizationReportProblem) -> Diagnostic {
    let diagnostic = Diagnostic::new(
        DiagnosticId::new(0),
        DiagnosticKind::LinkerOptimizationReportInvalid,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::link_optimization_report_problem(
        diagnostic_optimization_report_problem(problem),
    ));

    match problem {
        LinkOptimizationReportProblem::Inaccessible(kind) => {
            diagnostic.with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(*kind)))
        }
        LinkOptimizationReportProblem::Malformed(failure) => diagnostic.with_json_decode_location(*failure),
        LinkOptimizationReportProblem::Missing
        | LinkOptimizationReportProblem::UnsupportedFormat(_)
        | LinkOptimizationReportProblem::ToolchainMismatch(_)
        | LinkOptimizationReportProblem::DriverMismatch(_)
        | LinkOptimizationReportProblem::InconsistentCacheOutcomes
        | LinkOptimizationReportProblem::MissingResourceMeasurement => diagnostic,
    }
}

fn diagnostic_optimization_report_problem(
    problem: &LinkOptimizationReportProblem,
) -> DiagnosticLinkOptimizationReportProblem {
    match problem {
        LinkOptimizationReportProblem::Missing => DiagnosticLinkOptimizationReportProblem::Missing,
        LinkOptimizationReportProblem::Inaccessible(_) => DiagnosticLinkOptimizationReportProblem::Inaccessible,
        LinkOptimizationReportProblem::Malformed(failure) => {
            DiagnosticLinkOptimizationReportProblem::Malformed(DiagnosticDocumentParseKind::from(failure.kind()))
        }
        LinkOptimizationReportProblem::UnsupportedFormat(_) => {
            DiagnosticLinkOptimizationReportProblem::UnsupportedFormat
        }
        LinkOptimizationReportProblem::ToolchainMismatch(_) => {
            DiagnosticLinkOptimizationReportProblem::ToolchainMismatch
        }
        LinkOptimizationReportProblem::DriverMismatch(_) => DiagnosticLinkOptimizationReportProblem::DriverMismatch,
        LinkOptimizationReportProblem::InconsistentCacheOutcomes => {
            DiagnosticLinkOptimizationReportProblem::InconsistentCacheOutcomes
        }
        LinkOptimizationReportProblem::MissingResourceMeasurement => {
            DiagnosticLinkOptimizationReportProblem::MissingResourceMeasurement
        }
    }
}
