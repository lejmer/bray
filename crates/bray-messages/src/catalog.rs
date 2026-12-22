mod bundle;
pub(crate) mod english;
mod message;
mod template;

pub(crate) use bundle::MessageCatalog;
#[cfg(test)]
pub(crate) use english::{forbidden_internal_term, forbidden_ordinary_diagnostic_term, vague_predicate};
pub(crate) use english::{format_condition, format_source_location, format_source_span, format_value};
pub(crate) use message::CatalogMessage;
pub(crate) use template::{MessageTemplate, MessageTemplatePart};
