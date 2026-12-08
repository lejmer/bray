use super::common::validate_record_count;
use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error, read_u32};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::InterfaceSemantics;
use crate::wire::WireReader;
use crate::{InterfaceValidationError, ValidatedInterfaceSection};

pub(super) struct DeclarationRecordTables<'bytes> {
    pub(super) callable_signatures: RecordTable<'bytes>,
    pub(super) generic_declarations: RecordTable<'bytes>,
    pub(super) callable_parameter_defaults: RecordTable<'bytes>,
    pub(super) predicate_definitions: RecordTable<'bytes>,
    pub(super) declared_types: RecordTable<'bytes>,
    pub(super) type_representations: RecordTable<'bytes>,
}

pub(super) fn decode_declaration_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<DeclarationRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());
    let format_version = read_u32(&mut reader, crate::InterfaceValidationField::FormatRevision)?;

    if format_version != super::super::DECLARATION_SEMANTICS_FORMAT_VERSION {
        return Err(crate::semantic::codec::malformed(
            crate::InterfaceMalformedCause::ValueMismatch {
                field: crate::InterfaceValidationField::FormatRevision,
                expected: u64::from(super::super::DECLARATION_SEMANTICS_FORMAT_VERSION),
                actual: u64::from(format_version),
            },
        ));
    }

    let callable_signatures = RecordTable::read_from(&mut reader, context, section.tag())?;
    let generic_declarations = RecordTable::read_from(&mut reader, context, section.tag())?;
    let callable_parameter_defaults = RecordTable::read_from(&mut reader, context, section.tag())?;
    let predicate_definitions = RecordTable::read_from(&mut reader, context, section.tag())?;
    let declared_types = RecordTable::read_from(&mut reader, context, section.tag())?;
    let type_representations = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(
        section,
        [
            callable_signatures.len(),
            generic_declarations.len(),
            callable_parameter_defaults.len(),
            predicate_definitions.len(),
            declared_types.len(),
            type_representations.len(),
        ],
    )?;

    reader.finish().map_err(map_wire_error)?;

    Ok(DeclarationRecordTables {
        callable_signatures,
        generic_declarations,
        callable_parameter_defaults,
        predicate_definitions,
        declared_types,
        type_representations,
    })
}

pub(super) fn decode_declarations(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let tables = decode_declaration_tables(section, context)?;

    semantics.callable_signatures = tables.callable_signatures.decode_all(context, decode_value)?.into();
    semantics.generic_declarations = tables.generic_declarations.decode_all(context, decode_value)?.into();

    semantics.callable_parameter_defaults =
        tables.callable_parameter_defaults.decode_all(context, decode_value)?.into();

    semantics.predicate_definitions = tables.predicate_definitions.decode_all(context, decode_value)?.into();
    semantics.declared_types = tables.declared_types.decode_all(context, decode_value)?.into();
    semantics.type_representations = tables.type_representations.decode_all(context, decode_value)?.into();

    Ok(())
}
