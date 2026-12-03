use bray_symbols::{InterfaceSymbolId, PredicateDefinitionState};

use super::super::{
    bundle, declaration as codec, directory as directory_codec, template as template_codec,
};
use crate::semantic::codec::common::SemanticDecodeContext;
use crate::semantic::codec::traversal::decode_value;
use crate::{
    InterfaceCallableParameterDefault, InterfaceDeclarationTemplate, InterfacePredicateDefinition,
    InterfaceSectionTag, InterfaceSemanticRecord, InterfaceSemanticRecordKind, InterfaceSemantics,
    InterfaceSymbolReference, InterfaceValidationError, InterfaceValidationLimits,
    PackageInterfaceSurface, ValidatedInterfaceSection,
};

pub(super) fn decode_callable_parameter_default(
    sections: &[ValidatedInterfaceSection<'_>],
    surface: &PackageInterfaceSurface,
    owner: InterfaceSymbolId,
    limits: InterfaceValidationLimits,
    mut context: SemanticDecodeContext,
    directory: &[InterfaceSemanticRecord],
) -> Result<InterfaceSemantics, InterfaceValidationError> {
    let owner = InterfaceSymbolReference::Local(owner);

    let record = declaration_record(
        directory,
        &owner,
        InterfaceSemanticRecordKind::CallableParameterDefault,
    )?;

    let section = bundle::required_section(sections, InterfaceSectionTag::DeclarationSemantics)?;
    let tables = codec::decode_declaration_tables(section, &mut context)?;

    let default: InterfaceCallableParameterDefault = tables.callable_parameter_defaults.decode(
        record,
        &mut context,
        decode_value,
    )?;

    if default.parameter() != &owner {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    let semantics = InterfaceSemantics::new().with_declarations([], [], [default], []);

    semantics.validate(surface, limits)?;

    Ok(semantics)
}

pub(super) fn decode_predicate_definition(
    sections: &[ValidatedInterfaceSection<'_>],
    surface: &PackageInterfaceSurface,
    owner: InterfaceSymbolId,
    mut context: SemanticDecodeContext,
    directory: &[InterfaceSemanticRecord],
) -> Result<Option<InterfaceSemantics>, InterfaceValidationError> {
    let owner = InterfaceSymbolReference::Local(owner);

    let record = declaration_record(
        directory,
        &owner,
        InterfaceSemanticRecordKind::PredicateDefinition,
    )?;

    let section = bundle::required_section(sections, InterfaceSectionTag::DeclarationSemantics)?;
    let tables = codec::decode_declaration_tables(section, &mut context)?;

    let definition: InterfacePredicateDefinition = tables.predicate_definitions.decode(
        record,
        &mut context,
        decode_value,
    )?;

    // Parameter types and checked meanings may reach the complete semantic value graph.
    if !definition.signature().parameters().is_empty()
        || matches!(definition.state(), PredicateDefinitionState::Defined(_))
    {
        return Ok(None);
    }

    if definition.signature().owner() != owner {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    crate::semantic::validation::validate_predicate_definition(&definition, surface)?;

    let section = bundle::required_section(sections, InterfaceSectionTag::DeclarationTemplates)?;
    let templates = template_codec::decode_template_table(section, &mut context)?;

    let validate_templates =
        || validate_declaration_template_directory(directory, templates.len());

    match context.record_index() {
        Some(index) => index
            .declaration_templates
            .get_or_init(validate_templates)
            .clone()?,
        None => validate_templates()?,
    }

    let template_records = directory_codec::records_for_owner(
        directory,
        &owner,
        InterfaceSemanticRecordKind::DeclarationTemplate,
    );

    let mut predicate_template_count = 0_usize;

    for entry in template_records {
        let template: InterfaceDeclarationTemplate = templates.decode(
            entry.record(),
            &mut context,
            decode_value,
        )?;

        if template.owner() != &owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Declaration,
            ));
        }

        if crate::semantic::validation::validate_predicate_template(&template)? {
            predicate_template_count += 1;
        }
    }

    crate::semantic::validation::validate_predicate_template_count(
        &definition,
        predicate_template_count,
    )?;

    Ok(Some(InterfaceSemantics::new().with_declarations([], [], [], [definition])))
}

fn validate_declaration_template_directory(
    directory: &[InterfaceSemanticRecord],
    record_count: usize,
) -> Result<(), InterfaceValidationError> {
    let mut records = directory
        .iter()
        .filter(|entry| entry.kind() == InterfaceSemanticRecordKind::DeclarationTemplate)
        .map(|entry| {
            if entry.section() != InterfaceSectionTag::DeclarationTemplates {
                return Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Declaration,
                ));
            }

            usize::try_from(entry.record()).map_err(|_| {
                crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Declaration)
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    records.sort_unstable();

    if records.len() != record_count
        || !records
            .into_iter()
            .enumerate()
            .all(|(expected, actual)| expected == actual)
    {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    Ok(())
}

fn declaration_record(
    directory: &[InterfaceSemanticRecord],
    owner: &InterfaceSymbolReference,
    kind: InterfaceSemanticRecordKind,
) -> Result<u32, InterfaceValidationError> {
    let mut entries = directory_codec::records_for_owner(directory, owner, kind)
        .iter()
        .filter(|entry| entry.section() == InterfaceSectionTag::DeclarationSemantics);

    let Some(entry) = entries.next() else {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    };

    if entries.next().is_some() {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    Ok(entry.record())
}
