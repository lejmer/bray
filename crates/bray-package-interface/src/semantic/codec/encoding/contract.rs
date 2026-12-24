use super::bundle::section;
use super::model::EncodedSemanticSection;
use crate::semantic::codec::record::encode_record_table;
use crate::semantic::codec::traversal::encode_value;
use crate::wire::WireEncoder;
use crate::{InterfaceSectionTag, InterfaceSemantics};

pub(super) fn encode_contracts(semantics: &InterfaceSemantics) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encode_record_table(&mut encoder, &semantics.constraints, encode_value);
    encode_record_table(&mut encoder, &semantics.callable_contracts, encode_value);
    encode_record_table(&mut encoder, &semantics.call_facts, encode_value);
    encode_record_table(&mut encoder, &semantics.type_requirements, encode_value);
    encode_record_table(&mut encoder, &semantics.trait_refinements, encode_value);
    encode_record_table(&mut encoder, &semantics.generic_needs, encode_value);

    section(
        InterfaceSectionTag::Contracts,
        semantics.constraints.len()
            + semantics.callable_contracts.len()
            + semantics.call_facts.len()
            + semantics.type_requirements.len()
            + semantics.trait_refinements.len()
            + semantics.generic_needs.len(),
        encoder,
    )
}
