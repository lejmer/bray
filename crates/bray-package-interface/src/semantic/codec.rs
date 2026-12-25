mod coherence;
mod common;
pub(in crate::semantic) use common::{
    broken_declaration_rule, broken_rule, broken_template_rule, invalid_discriminant, malformed, missing_slot,
    unsupported,
};
mod decoding;
mod encoding;
mod index;
mod record;
mod traversal;

pub(super) use common::{DECLARATION_SEMANTICS_FORMAT_VERSION, DECLARATION_TEMPLATE_FORMAT_VERSION};
pub(crate) use common::{SemanticDecodeContext, read_symbol_reference, write_symbol_reference};
pub use decoding::decode_semantics;
pub(crate) use decoding::{
    COMPLETE_SEMANTIC_SECTIONS, decode_inspection_records, decode_selected_checked_template,
    decode_selected_semantic_graph, decode_selected_template_values, decode_semantics_with_context,
    decode_source_provenance, decode_template_payload, selected_semantic_sections, validate_decode_allocation,
};
pub use encoding::{EncodedSemanticSection, encode_semantics};
pub(crate) use encoding::{encode_template_payload, encode_validated_semantics};
pub(crate) use index::SemanticRecordIndex;
pub(crate) use traversal::{decode_variant, encode_value};
