use super::bundle::section;
use super::model::EncodedSemanticSection;
use crate::semantic::codec::record::encode_record_table;
use crate::semantic::codec::traversal::encode_value;
use crate::wire::WireEncoder;
use crate::{InterfaceSectionTag, InterfaceSemantics};

pub(super) fn encode_types(semantics: &InterfaceSemantics) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encode_record_table(&mut encoder, &semantics.substitutions, encode_value);
    encode_record_table(&mut encoder, &semantics.trait_applications, encode_value);
    encode_record_table(&mut encoder, &semantics.callable_instances, encode_value);
    encode_record_table(&mut encoder, &semantics.implementation_instances, encode_value);
    encode_record_table(&mut encoder, &semantics.types, encode_value);

    section(
        InterfaceSectionTag::SemanticTypes,
        semantics.substitutions.len()
            + semantics.trait_applications.len()
            + semantics.callable_instances.len()
            + semantics.implementation_instances.len()
            + semantics.types.len(),
        encoder,
    )
}

pub(super) fn encode_constants(semantics: &InterfaceSemantics) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encode_record_table(&mut encoder, &semantics.constant_values, encode_value);
    encode_record_table(&mut encoder, &semantics.constant_terms, encode_value);

    section(
        InterfaceSectionTag::Constants,
        semantics.constant_values.len() + semantics.constant_terms.len(),
        encoder,
    )
}
