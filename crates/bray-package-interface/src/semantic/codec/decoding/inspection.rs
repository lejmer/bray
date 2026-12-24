use crate::inspection::{InterfaceInspectionRecord, InterfaceInspectionRecordKind};
use crate::semantic::codec::common::SemanticDecodeContext;
use crate::{
    InterfaceSectionTag, InterfaceSemantics, InterfaceSourceProvenance, InterfaceValidationError,
    InterfaceValidationLimits, ValidatedInterfaceSection,
};

use super::{bundle, contract, declaration, directory, surface, template, value};

pub(crate) fn decode_inspection_records(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    bundle::validate_decode_allocation(&[section], limits)?;

    let mut context = SemanticDecodeContext::new(limits);
    let mut decoded = InterfaceSemantics::new();

    match section.tag() {
        InterfaceSectionTag::SemanticRecordDirectory => inspect_semantic_directory(section, limits, &mut context),
        InterfaceSectionTag::SemanticTypes => inspect_types(section, &mut context),
        InterfaceSectionTag::Constants => inspect_constants(section, &mut context, &mut decoded),
        InterfaceSectionTag::Contracts => inspect_contracts(section, &mut context, &mut decoded),
        InterfaceSectionTag::DeclarationSemantics => inspect_declarations(section, &mut context, &mut decoded),
        InterfaceSectionTag::DeclarationTemplates => inspect_templates(section, &mut context, &mut decoded),
        InterfaceSectionTag::Implementations => inspect_implementations(section, limits, &mut context, &mut decoded),
        InterfaceSectionTag::TargetDependencies => {
            inspect_target_dependencies(section, limits, &mut context, &mut decoded)
        }
        InterfaceSectionTag::SourceProvenance => inspect_provenance(section, limits, &mut context, &mut decoded),
        InterfaceSectionTag::Strings
        | InterfaceSectionTag::PackageMetadata
        | InterfaceSectionTag::Dependencies
        | InterfaceSectionTag::SymbolIdentities
        | InterfaceSectionTag::Relationships
        | InterfaceSectionTag::ExportedLookup => {
            Err(crate::semantic::codec::malformed(crate::InterfaceMalformedCause::Unsupported {
                field: crate::InterfaceValidationField::SectionTag,
            }))
        }
    }
}

pub(crate) fn decode_source_provenance(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
) -> Result<std::sync::Arc<[InterfaceSourceProvenance]>, InterfaceValidationError> {
    bundle::validate_decode_allocation(&[section], limits)?;

    let mut decoded = InterfaceSemantics::new();

    surface::decode_provenance(section, limits, &mut SemanticDecodeContext::new(limits), &mut decoded)?;

    Ok(decoded.provenance)
}

fn inspect_semantic_directory(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    let directory = directory::decode_semantic_directory(section, limits, context)?;

    Ok(vec![record(
        InterfaceInspectionRecordKind::SymbolSemantics,
        directory.len(),
    )])
}

fn inspect_types(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    let decoded = value::decode_types(section, context)?;

    Ok(vec![
        record(InterfaceInspectionRecordKind::GenericSubstitutions, decoded.substitutions.len()),
        record(
            InterfaceInspectionRecordKind::TraitApplications,
            decoded.trait_applications.len(),
        ),
        record(
            InterfaceInspectionRecordKind::CallableInstances,
            decoded.callable_instances.len(),
        ),
        record(
            InterfaceInspectionRecordKind::ImplementationInstances,
            decoded.implementation_instances.len(),
        ),
        record(InterfaceInspectionRecordKind::SemanticTypes, decoded.types.len()),
    ])
}

fn inspect_constants(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    decoded: &mut InterfaceSemantics,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    value::decode_constants(section, context, decoded)?;

    Ok(vec![
        record(InterfaceInspectionRecordKind::ConstantValues, decoded.constant_values.len()),
        record(InterfaceInspectionRecordKind::ConstantTerms, decoded.constant_terms.len()),
    ])
}

fn inspect_contracts(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    decoded: &mut InterfaceSemantics,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    contract::decode_contracts(section, context, decoded)?;

    Ok(vec![
        record(InterfaceInspectionRecordKind::Constraints, decoded.constraints.len()),
        record(
            InterfaceInspectionRecordKind::CallableContracts,
            decoded.callable_contracts.len(),
        ),
        record(InterfaceInspectionRecordKind::CallFacts, decoded.call_facts.len()),
        record(InterfaceInspectionRecordKind::TypeRequirements, decoded.type_requirements.len()),
        record(InterfaceInspectionRecordKind::TraitRefinements, decoded.trait_refinements.len()),
        record(InterfaceInspectionRecordKind::GenericNeeds, decoded.generic_needs.len()),
    ])
}

fn inspect_declarations(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    decoded: &mut InterfaceSemantics,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    declaration::decode_declarations(section, context, decoded)?;

    Ok(vec![
        record(
            InterfaceInspectionRecordKind::CallableSignatures,
            decoded.callable_signatures.len(),
        ),
        record(
            InterfaceInspectionRecordKind::GenericDeclarations,
            decoded.generic_declarations.len(),
        ),
        record(
            InterfaceInspectionRecordKind::CallableParameterDefaults,
            decoded.callable_parameter_defaults.len(),
        ),
        record(
            InterfaceInspectionRecordKind::PredicateDefinitions,
            decoded.predicate_definitions.len(),
        ),
        record(
            InterfaceInspectionRecordKind::TypeRepresentations,
            decoded.type_representations.len(),
        ),
    ])
}

fn inspect_templates(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    decoded: &mut InterfaceSemantics,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    template::decode_templates(section, context, decoded)?;

    Ok(vec![record(
        InterfaceInspectionRecordKind::DeclarationTemplates,
        decoded.declaration_templates.len(),
    )])
}

fn inspect_implementations(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    decoded: &mut InterfaceSemantics,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    surface::decode_implementations(section, limits, context, decoded)?;

    Ok(vec![
        record(InterfaceInspectionRecordKind::Implementations, decoded.implementations.len()),
        record(InterfaceInspectionRecordKind::Coherence, decoded.coherence.len()),
    ])
}

fn inspect_target_dependencies(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    decoded: &mut InterfaceSemantics,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    surface::decode_target_dependencies(section, limits, context, decoded)?;

    Ok(vec![
        record(
            InterfaceInspectionRecordKind::TargetProperties,
            decoded.target_dependencies.len(),
        ),
        record(InterfaceInspectionRecordKind::AbiDependencies, decoded.abi_dependencies.len()),
        record(
            InterfaceInspectionRecordKind::RuntimeRequirements,
            decoded.runtime_requirements.len(),
        ),
    ])
}

fn inspect_provenance(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    decoded: &mut InterfaceSemantics,
) -> Result<Vec<InterfaceInspectionRecord>, InterfaceValidationError> {
    surface::decode_provenance(section, limits, context, decoded)?;

    Ok(vec![record(
        InterfaceInspectionRecordKind::SourceProvenance,
        decoded.provenance.len(),
    )])
}

fn record(kind: InterfaceInspectionRecordKind, count: usize) -> InterfaceInspectionRecord {
    InterfaceInspectionRecord::new(kind, u64::try_from(count).unwrap_or(u64::MAX))
}
