use super::bundle::section;
use super::model::EncodedSemanticSection;
use crate::semantic::codec::common::write_symbol_reference;
use crate::semantic::codec::record::encode_record_table;
use crate::semantic::codec::traversal::encode_value;
use crate::wire::WireEncoder;
use crate::{InterfaceSectionTag, InterfaceSemantics};

pub(super) fn encode_contracts(semantics: &InterfaceSemantics) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encode_record_table(
        &mut encoder,
        &semantics.dependency_contracts,
        encode_value,
    );

    encode_record_table(
        &mut encoder,
        &semantics.constraints,
        |encoder, constraint| {
            write_symbol_reference(encoder, &constraint.owner);
            encode_value(encoder, &constraint.constraint);
        },
    );

    encode_record_table(
        &mut encoder,
        &semantics.callable_contracts,
        |encoder, contract| {
            write_symbol_reference(encoder, &contract.owner);
            encode_value(encoder, &contract.contract);
        },
    );

    section(
        InterfaceSectionTag::Contracts,
        semantics.dependency_contracts.len()
            + semantics.constraints.len()
            + semantics.callable_contracts.len(),
        encoder,
    )
}
