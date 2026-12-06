/// Decodes fixture text as recorded profile report text.
pub(crate) fn text(value: &str) -> bray_profile::ProfileText {
    serde_json::from_value(serde_json::Value::from(value)).expect("fixture text decodes")
}
