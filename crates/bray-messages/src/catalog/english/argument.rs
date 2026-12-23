mod callable;
#[cfg(test)]
mod catalog;
mod condition;
mod emission;
mod inspection;
mod interface;
mod native;
mod project;
mod role;
mod selection;
mod semantics;
mod source;
mod syntax;
mod target;
mod test_protocol;
mod value;

#[cfg(test)]
pub(super) use catalog::USER_FACING_SOURCES;
pub(crate) use condition::format_condition;
pub(crate) use native::format_english_document_parse_kind;
pub(crate) use project::{format_english_process_failure_cause, format_english_project_command_failure};
pub(crate) use source::{
    format_english_artifact_kind, format_english_type, format_source_location, format_source_span,
};
pub(crate) use test_protocol::{format_english_test_protocol_limit, format_english_test_protocol_malformed};
pub(crate) use value::format_value;

// rust-style: allow(separate-test-module, reason = "the tests format values that come from many argument modules together")
#[cfg(test)]
mod tests;
