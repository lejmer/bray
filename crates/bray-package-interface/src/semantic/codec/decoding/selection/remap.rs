use bray_symbols::SemanticValue;

use super::mapping::RecordMaps;
use super::model::{RecordSet, SelectedRecords};
use crate::{InterfaceIds, InterfaceValidationError};
use crate::semantic::model::{InterfaceSemantics, Renumber, RenumberIds};

/// Remaps a template's selected values and keeps the slot maps its decoder reads through.
pub(super) fn remap_selected_template_values(
    records: SelectedRecords,
) -> Result<(InterfaceSemantics, crate::ExecutableTemplateSlots), InterfaceValidationError> {
    let slots = RecordMaps::new(&records)?.template_slots();

    Ok((remap_selected_records(records)?, slots))
}

pub(super) fn remap_selected_records(
    records: SelectedRecords,
) -> Result<InterfaceSemantics, InterfaceValidationError> {
    let maps = RecordMaps::new(&records)?;

    let substitutions = renumber(records.substitutions, &maps)?;
    let trait_applications = renumber(records.trait_applications, &maps)?;
    let callable_instances = renumber(records.callable_instances, &maps)?;
    let implementation_instances = renumber(records.implementation_instances, &maps)?;
    let types = renumber(records.types, &maps)?;

    let constant_values = renumber(records.constant_values, &maps)?;
    let constant_terms = renumber(records.constant_terms, &maps)?;
    let dependency_contracts = renumber(records.dependency_contracts, &maps)?;

    let constraints = records
        .constraints
        .into_values()
        .map(|mut constraint| {
            constraint.constraint = constraint.constraint.map_ids(&mut Renumber(&maps))?;

            Ok(constraint)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let callable_signatures = records
        .callable_signatures
        .into_values()
        .map(|mut signature| {
            signature.callable_type = maps.type_id(signature.callable_type)?;
            signature.result = maps.type_id(signature.result)?;

            signature.result_dependencies =
                maps.dependency_contract_id(signature.result_dependencies)?;

            if let Some(receiver) = &mut signature.receiver {
                receiver.ty = maps.type_id(receiver.ty)?;
            }

            Ok(signature)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let callable_contracts = records
        .callable_contracts
        .into_values()
        .map(|mut contract| {
            contract.contract = contract.contract.map_ids(&mut Renumber(&maps))?;

            Ok(contract)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let generic_declarations = records.generic_declarations.into_values();
    let callable_parameter_defaults = records.callable_parameter_defaults.into_values();

    let declared_types = records
        .declared_types
        .into_values()
        .map(|declared_type| {
            Ok(crate::InterfaceDeclaredType::new(
                declared_type.owner().clone(),
                maps.type_id(declared_type.ty())?,
            ))
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let implementations = records
        .implementations
        .into_values()
        .map(|mut implementation| {
            implementation.subject = maps.type_id(implementation.subject)?;

            implementation.trait_application = implementation
                .trait_application
                .map(|application| maps.trait_application_id(application))
                .transpose()?;

            Ok(implementation)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let coherence = records
        .coherence
        .into_values()
        .map(|mut coherence| {
            coherence.subject = maps.type_id(coherence.subject)?;
            coherence.trait_application = maps.trait_application_id(coherence.trait_application)?;

            Ok(coherence)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let target_dependencies = records
        .target_dependencies
        .into_values()
        .map(|mut target| {
            target.value = maps.constant_value_id(target.value)?;

            Ok(target)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let runtime_requirements = records.runtime_requirements.into_values();

    let type_representations = records.type_representations.into_values()
        .map(|mut representation| {
            representation.try_map_types(|ty| maps.type_id(ty))?;

            Ok(representation)
        }).collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let semantics = remap_templates(
        records.checked_templates,
        records.declaration_templates,
        records.support_entities,
        &maps,
    )?;

    Ok(semantics
        .with_applications(
            substitutions,
            trait_applications,
            callable_instances,
            implementation_instances,
        )
        .with_values(dependency_contracts, types, constant_values, constant_terms)
        .with_contracts(constraints, callable_contracts)
        .with_declarations(
            callable_signatures,
            generic_declarations,
            callable_parameter_defaults,
            [],
        )
        .with_declared_types(declared_types)
        .with_type_representations(type_representations)
        .with_implementations(implementations, coherence)
        .with_target_dependencies(target_dependencies, [])
        .with_runtime_requirements(runtime_requirements))
}

fn remap_templates(
    checked_templates: RecordSet<crate::InterfaceCheckedTemplate>,
    declaration_templates: RecordSet<crate::InterfaceDeclarationTemplate>,
    support_entities: RecordSet<crate::semantic::model::InterfaceSupportEntity>,
    maps: &RecordMaps,
) -> Result<InterfaceSemantics, InterfaceValidationError> {
    let checked_templates = checked_templates
        .into_values()
        .map(|template| template.try_map_references(&mut &*maps))
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let declaration_templates = declaration_templates
        .into_values()
        .map(|declaration| {
            let entity = maps.support_entity_id(declaration.entity())?;

            Ok(declaration.with_entity(entity))
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let support_entities = support_entities
        .into_values()
        .map(|entity| remap_support_entity(entity, maps))
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    Ok(InterfaceSemantics::new().with_templates(checked_templates, declaration_templates, support_entities))
}

fn remap_support_entity(
    entity: crate::semantic::model::InterfaceSupportEntity,
    maps: &RecordMaps,
) -> Result<crate::semantic::model::InterfaceSupportEntity, InterfaceValidationError> {
    use crate::semantic::model::{InterfaceSupportEntity, InterfaceSupportImplementation};

    Ok(match entity {
        InterfaceSupportEntity::CheckedTemplate(template) => {
            InterfaceSupportEntity::CheckedTemplate(maps.checked_template_id(template)?)
        }
        InterfaceSupportEntity::Implementation(implementation) => {
            InterfaceSupportEntity::Implementation(InterfaceSupportImplementation::new(
                implementation.declaration().clone(),
                maps.type_id(implementation.subject())?,
                implementation.trait_application().map(|application| maps.trait_application_id(application)).transpose()?,
            ))
        }
        InterfaceSupportEntity::Declaration(declaration) => InterfaceSupportEntity::Declaration(declaration),
    })
}

fn renumber<T: SemanticValue<InterfaceIds>>(
    records: RecordSet<T>,
    maps: &RecordMaps,
) -> Result<Vec<T::Mapped<InterfaceIds>>, InterfaceValidationError> {
    records.into_values().map(|value| value.map_ids(&mut Renumber(maps))).collect()
}
