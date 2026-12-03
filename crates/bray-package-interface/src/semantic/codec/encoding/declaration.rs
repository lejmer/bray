use super::bundle::section;
use super::model::EncodedSemanticSection;
use crate::semantic::codec::record::encode_record_table;
use crate::semantic::codec::traversal::encode_value;
use crate::wire::WireEncoder;
use crate::{InterfaceSectionTag, InterfaceSemantics};

pub(super) fn encode_declaration_semantics(
    semantics: &InterfaceSemantics,
) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encoder.write_u32(super::super::DECLARATION_SEMANTICS_FORMAT_VERSION);

    encode_record_table(&mut encoder, &semantics.callable_signatures, encode_value);
    encode_record_table(&mut encoder, &semantics.generic_declarations, encode_value);
    encode_record_table(&mut encoder, &semantics.callable_parameter_defaults, encode_value);
    encode_record_table(&mut encoder, &semantics.predicate_definitions, encode_value);
    encode_record_table(&mut encoder, &semantics.declared_types, encode_value);
    encode_record_table(&mut encoder, &semantics.type_representations, encode_value);

    section(
        InterfaceSectionTag::DeclarationSemantics,
        semantics.callable_signatures.len()
            + semantics.generic_declarations.len()
            + semantics.callable_parameter_defaults.len()
            + semantics.predicate_definitions.len()
            + semantics.declared_types.len()
            + semantics.type_representations.len(),
        encoder,
    )
}
