use super::common::validate_record_count;
use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::InterfaceSemantics;
use crate::wire::WireReader;
use crate::{InterfaceValidationError, ValidatedInterfaceSection};

pub(super) struct ContractRecordTables<'bytes> {
    pub(super) constraints: RecordTable<'bytes>,
    pub(super) callables: RecordTable<'bytes>,
    pub(super) call_facts: RecordTable<'bytes>,
    pub(super) type_requirements: RecordTable<'bytes>,
    pub(super) trait_refinements: RecordTable<'bytes>,
    pub(super) generic_needs: RecordTable<'bytes>,
}

pub(super) fn decode_contract_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<ContractRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());

    let constraints = RecordTable::read_from(&mut reader, context, section.tag())?;
    let callables = RecordTable::read_from(&mut reader, context, section.tag())?;
    let call_facts = RecordTable::read_from(&mut reader, context, section.tag())?;
    let type_requirements = RecordTable::read_from(&mut reader, context, section.tag())?;
    let trait_refinements = RecordTable::read_from(&mut reader, context, section.tag())?;
    let generic_needs = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(
        section,
        [
            constraints.len(),
            callables.len(),
            call_facts.len(),
            type_requirements.len(),
            trait_refinements.len(),
            generic_needs.len(),
        ],
    )?;

    reader.finish().map_err(map_wire_error)?;

    Ok(ContractRecordTables {
        constraints,
        callables,
        call_facts,
        type_requirements,
        trait_refinements,
        generic_needs,
    })
}

pub(super) fn decode_contracts(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let tables = decode_contract_tables(section, context)?;

    let constraints = tables.constraints.decode_all(context, decode_value)?;

    let callables = tables.callables.decode_all(context, decode_value)?;

    let call_facts = tables.call_facts.decode_all(context, decode_value)?;

    let type_requirements = tables.type_requirements.decode_all(context, decode_value)?;

    let trait_refinements = tables.trait_refinements.decode_all(context, decode_value)?;

    let generic_needs = tables.generic_needs.decode_all(context, decode_value)?;

    semantics.constraints = constraints.into();
    semantics.callable_contracts = callables.into();
    semantics.call_facts = call_facts.into();
    semantics.type_requirements = type_requirements.into();
    semantics.trait_refinements = trait_refinements.into();
    semantics.generic_needs = generic_needs.into();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SemanticDecodeContext, WireReader};
    use crate::InterfaceValidationField;
    use crate::InterfaceValidationLimits;
    use crate::semantic::codec::invalid_discriminant;
    use bray_symbols::PredicateSemanticSummary;

    #[test]
    fn predicate_checking_domains_decode_and_reject_unknown_tags() {
        for (tag, domain) in [
            (1, bray_symbols::PredicateDomain::Value),
            (2, bray_symbols::PredicateDomain::Trusted),
            (3, bray_symbols::PredicateDomain::Execution),
            (4, bray_symbols::PredicateDomain::Storage),
        ] {
            let predicate =
                PredicateSemanticSummary::new().with_condition(Some(crate::InterfaceConstantTermId::new(7)), domain);

            let decode = |words: [u32; 4]| {
                let bytes = words.map(u32::to_le_bytes).concat();
                let limits = InterfaceValidationLimits::default();

                crate::semantic::codec::traversal::decode_value::<PredicateSemanticSummary<crate::InterfaceIds>>(
                    &mut WireReader::new(&bytes),
                    &mut SemanticDecodeContext::new(limits),
                )
            };

            // The last word is the absent assertion message.
            assert_eq!(decode([1, 7, tag, 0]), Ok(predicate));

            assert_eq!(
                decode([1, 7, 5, 0]),
                Err(invalid_discriminant(InterfaceValidationField::Declaration, 5))
            );
        }
    }
}
