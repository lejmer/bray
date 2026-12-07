use bray_diagnostics::{DiagnosticArg, DiagnosticArgName};
use bray_source::{SourceLocation, SourceSpan};

use crate::catalog::{
    format_condition as format_english_condition, format_source_location as format_english_source_location,
    format_source_span as format_english_source_span, format_value as format_english_value,
};
use crate::locale::DiagnosticLocale;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ArgumentFormatter {
    locale: DiagnosticLocale,
}

impl ArgumentFormatter {
    pub(crate) const fn new(locale: DiagnosticLocale) -> Self {
        Self { locale }
    }

    /// Formats the argument `name`, or returns `None` when `args` does not carry it.
    pub(crate) fn format_named_arg(self, args: &[DiagnosticArg], name: DiagnosticArgName) -> Option<String> {
        let arg = args.iter().find(|arg| arg.name() == name)?;

        Some(match self.locale {
            DiagnosticLocale::English => format_english_value(name, arg.value()),
        })
    }
}

pub(crate) fn format_condition(locale: DiagnosticLocale, condition: &bray_diagnostics::DiagnosticCondition) -> String {
    match locale {
        DiagnosticLocale::English => format_english_condition(condition),
    }
}

pub(crate) fn format_source_span(locale: DiagnosticLocale, span: SourceSpan) -> String {
    match locale {
        DiagnosticLocale::English => format_english_source_span(span),
    }
}

pub(crate) fn format_source_location(locale: DiagnosticLocale, location: SourceLocation<'_>) -> String {
    match locale {
        DiagnosticLocale::English => format_english_source_location(location),
    }
}
