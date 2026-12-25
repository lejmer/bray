mod bundle;
pub(super) mod common;
pub(super) mod contract;
mod declaration;
mod directory;
mod inspection;
mod selection;
mod surface;
mod template;
#[cfg(test)]
mod test_support;
pub(super) mod value;

pub use bundle::decode_semantics;
pub(crate) use bundle::{
    COMPLETE_SEMANTIC_SECTIONS, decode_selected_checked_template, decode_selected_semantic_graph,
    decode_selected_template_values, decode_semantics_with_context, selected_semantic_sections,
    validate_decode_allocation,
};
pub(crate) use inspection::{decode_inspection_records, decode_source_provenance};
pub(crate) use template::decode_template_payload;
