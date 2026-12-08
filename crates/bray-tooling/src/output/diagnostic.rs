mod json;
mod source_map;
#[cfg(test)]
pub(crate) mod test_support;
mod text;
mod writer;

#[cfg(feature = "analysis")]
pub use json::diagnostic_evaluation_failure_json;
#[cfg(feature = "analysis")]
pub(crate) use json::{DiagnosticJson, diagnostic_jsons};
pub use json::{test_protocol_limit_json, test_protocol_malformed_json};
pub use writer::{write_diagnostic_groups, write_diagnostics};
