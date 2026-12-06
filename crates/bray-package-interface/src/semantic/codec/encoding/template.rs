use super::bundle::section;
use super::model::EncodedSemanticSection;
use crate::semantic::codec::record::encode_record_table;
use crate::semantic::codec::traversal::encode_value;
use crate::semantic::model::InterfaceCheckedTemplate;
use crate::wire::WireEncoder;
use crate::{InterfaceSectionTag, InterfaceSemantics};

pub(super) fn encode_templates(semantics: &InterfaceSemantics) -> EncodedSemanticSection {
    let mut encoder = WireEncoder::new();

    encoder.write_u32(super::super::DECLARATION_TEMPLATE_FORMAT_VERSION);

    encode_record_table(&mut encoder, &semantics.declaration_templates, encode_value);

    section(
        InterfaceSectionTag::DeclarationTemplates,
        semantics.declaration_templates.len(),
        encoder,
    )
}

pub(crate) fn encode_template_payload(template: &InterfaceCheckedTemplate) -> Vec<u8> {
    let mut encoder = WireEncoder::new();

    encode_value(&mut encoder, template);

    encoder.into_bytes()
}
