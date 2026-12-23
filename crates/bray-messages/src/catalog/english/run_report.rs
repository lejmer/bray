use bray_diagnostics::{DiagnosticName, DiagnosticType};

use super::argument::format_english_type;

pub(crate) fn cleanup_failure(
    error: &DiagnosticType,
    declaration: &DiagnosticName,
    location: Option<(&str, u32)>,
) -> (String, String) {
    let error = format_english_type(error);
    let location = location.map_or_else(String::new, |(file, line)| format!(" at {file}:{line}"));

    (
        "cleanup failed: error ".to_owned(),
        format!(" of type {error} from {declaration}{location}\n"),
    )
}

pub(crate) fn unreadable_value(ty: &DiagnosticType) -> String {
    format!("<{}>", format_english_type(ty))
}
