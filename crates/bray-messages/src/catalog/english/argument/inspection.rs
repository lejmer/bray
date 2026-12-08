pub(super) fn format_english_inspection_failure(failure: &bray_diagnostics::DiagnosticInspectionFailure) -> String {
    use bray_diagnostics::DiagnosticInspectionFailure as Failure;

    match failure {
        Failure::Source { format, cause } => {
            format!(
                "{} source inspection {}",
                inspection_format(*format),
                inspection_detail_cause(cause)
            )
        }
        Failure::Token { format, cause } => {
            format!(
                "{} token inspection {}",
                inspection_format(*format),
                inspection_detail_cause(cause)
            )
        }
        Failure::Syntax { format, cause } => {
            format!(
                "{} syntax inspection {}",
                inspection_format(*format),
                inspection_detail_cause(cause)
            )
        }
        Failure::Declaration { format, cause } => {
            format!(
                "{} declaration inspection {}",
                inspection_format(*format),
                inspection_detail_cause(cause)
            )
        }
        Failure::Symbol { format, cause } => {
            format!(
                "{} symbol inspection {}",
                inspection_format(*format),
                symbol_inspection_cause(cause)
            )
        }
        Failure::Bound { target, format, cause } => format!(
            "{} bound-tree inspection for {} {}",
            inspection_format(*format),
            inspection_target(*target),
            bound_inspection_cause(cause)
        ),
        Failure::Lowered { target, format, cause } => {
            format!(
                "{} lowered-tree inspection for {} {}",
                inspection_format(*format),
                inspection_target(*target),
                lowered_inspection_cause(cause)
            )
        }
        Failure::Mir { target, format, cause } => format!(
            "{} MIR inspection for {} {}",
            inspection_format(*format),
            inspection_target(*target),
            lowered_inspection_cause(cause)
        ),
    }
}

const fn inspection_format(format: bray_diagnostics::DiagnosticInspectionOutputFormat) -> &'static str {
    use bray_diagnostics::DiagnosticInspectionOutputFormat as Format;

    match format {
        Format::Text => "text",
        Format::Json => "JSON",
    }
}

fn inspection_target(target: bray_diagnostics::DiagnosticInspectionTarget) -> String {
    target.position.map_or_else(
        || format!("source {}", target.source_id),
        |position| format!("source {} at byte {position}", target.source_id),
    )
}

fn symbol_inspection_cause(cause: &bray_diagnostics::DiagnosticSymbolInspectionFailure) -> String {
    match cause {
        bray_diagnostics::DiagnosticSymbolInspectionFailure::Evaluation(failure) => {
            super::native::format_english_emission_evaluation_failure(failure)
        }
        bray_diagnostics::DiagnosticSymbolInspectionFailure::Detail(detail) => inspection_detail_cause(detail),
    }
}

fn bound_inspection_cause(cause: &bray_diagnostics::DiagnosticBoundInspectionFailure) -> String {
    use bray_diagnostics::DiagnosticBoundInspectionFailure as Cause;

    match cause {
        Cause::Evaluation(failure) => {
            return super::native::format_english_emission_evaluation_failure(failure);
        }
        Cause::Source => "requires a loaded source and a byte position within that source",
        Cause::Detail(detail) => return inspection_detail_cause(detail),
    }
    .to_owned()
}

fn lowered_inspection_cause(cause: &bray_diagnostics::DiagnosticLoweredInspectionFailure) -> String {
    use bray_diagnostics::DiagnosticLoweredInspectionFailure as Cause;

    match cause {
        Cause::Evaluation(failure) => {
            return super::native::format_english_emission_evaluation_failure(failure);
        }
        Cause::Source => "requires a loaded source and a byte position within that source",
        Cause::Detail(detail) => return inspection_detail_cause(detail),
    }
    .to_owned()
}

fn inspection_detail_cause(detail: &bray_diagnostics::DiagnosticInspectionFailureDetail) -> String {
    use bray_diagnostics::DiagnosticInspectionFailureReason as Reason;
    use bray_diagnostics::DiagnosticInspectionResource as Resource;

    let message = match detail.reason() {
        Reason::ResourceLimit(Resource::SourceTextBytes) => "exceeds the supported source size",
        Reason::ResourceLimit(Resource::SourceLineCount) => "exceeds the supported source line count",
        Reason::ResourceLimit(Resource::TypeDepth) => "exceeds the supported type nesting depth",
        Reason::ResourceLimit(Resource::StorageAlternativeCount) => {
            "exceeds the supported number of storage alternatives"
        }
        Reason::SourceJson
        | Reason::TokenJson
        | Reason::SyntaxJson
        | Reason::DeclarationJson
        | Reason::SymbolJson
        | Reason::BoundJson
        | Reason::LoweredJson => "could not serialize its JSON report",
    };

    super::native::format_failure_detail(message, detail.facts())
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticFailureFact, DiagnosticInspectionFailureDetail, DiagnosticInspectionFailureReason,
        DiagnosticInspectionResource,
    };

    #[test]
    fn inspection_failures_render_their_specific_limit_and_report() {
        let limit = DiagnosticInspectionFailureDetail::new(
            DiagnosticInspectionFailureReason::ResourceLimit(DiagnosticInspectionResource::TypeDepth),
            [],
        )
        .with_facts([DiagnosticFailureFact::SupportedLimit(256)]);

        let rendered = super::inspection_detail_cause(&limit);

        assert!(rendered.contains("type nesting depth"));
        assert!(rendered.contains("supported limit: 256"));

        let report = DiagnosticInspectionFailureDetail::new(DiagnosticInspectionFailureReason::BoundJson, [])
            .with_facts([DiagnosticFailureFact::HostReport(
                bray_diagnostics::DiagnosticForeignText::of(&std::io::Error::other("invalid map key")),
            )]);

        let rendered = super::inspection_detail_cause(&report);

        assert!(rendered.contains("JSON report"));
        assert!(rendered.contains("invalid map key"));
    }
}
