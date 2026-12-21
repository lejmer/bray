use bray_diagnostics::{DiagnosticLayoutMeasure, DiagnosticTargetDependency, DiagnosticTargetValue};

use super::super::source::{format_english_quoted_code, format_english_type};

pub(in super::super) const fn format_english_target_predicate_value_kind(
    kind: bray_diagnostics::DiagnosticTargetPredicateValueKind,
) -> &'static str {
    use bray_diagnostics::DiagnosticTargetPredicateValueKind as Kind;

    match kind {
        Kind::String => "string",
        Kind::UnsignedInteger => "unsigned integer",
        Kind::Boolean => "Boolean",
    }
}

pub(in super::super) fn format_english_target_dependency(dependency: &DiagnosticTargetDependency) -> String {
    match dependency {
        DiagnosticTargetDependency::Property(path) => format_english_quoted_code(path.as_str()),
        DiagnosticTargetDependency::Layout { ty, measure } => {
            let measure = match measure {
                DiagnosticLayoutMeasure::Size => "size",
                DiagnosticLayoutMeasure::Alignment => "alignment",
                DiagnosticLayoutMeasure::TrailingOffset => "trailing storage offset",
                DiagnosticLayoutMeasure::TrailingStride => "trailing element stride",
            };

            format!("the {measure} of {}", format_english_type(ty))
        }
    }
}

pub(in super::super) fn format_english_target_value(value: &DiagnosticTargetValue) -> String {
    match value {
        DiagnosticTargetValue::String(value) => format!("{:?}", value.bounded()),
        DiagnosticTargetValue::Integer(value) => value.to_string(),
        DiagnosticTargetValue::Boolean(value) => value.to_string(),
    }
}
