mod bundle;
pub(crate) mod english;
#[cfg(any(test, feature = "test-support"))]
mod fixture;
mod message;
mod template;

pub(crate) use bundle::MessageCatalog;
#[cfg(test)]
pub(crate) use english::{forbidden_internal_term, forbidden_ordinary_diagnostic_term, vague_predicate};
pub(crate) use english::{format_condition, format_source_location, format_source_span, format_value};
#[cfg(any(test, feature = "test-support"))]
pub use fixture::write_translated_bundle;
pub(crate) use message::CatalogMessage;
pub(crate) use template::{MessageTemplate, MessageTemplatePart};
