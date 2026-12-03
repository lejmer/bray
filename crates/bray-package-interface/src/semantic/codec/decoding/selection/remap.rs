use bray_symbols::SemanticValue;
use std::sync::Arc;

use super::mapping::RecordMaps;
use super::model::{RecordSet, SelectedRecords};
use crate::{InterfaceIds, InterfaceValidationError};
use crate::semantic::model::{
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantTermId,
    InterfaceConstantValue, InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceSemantics,
    Renumber, RenumberIds,
};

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

    let constant_values = records
        .constant_values
        .into_values()
        .map(|mut value| {
            remap_constant_value(&mut value, &maps)?;

            Ok(value)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

    let constant_terms = records
        .constant_terms
        .into_values()
        .map(|mut term| {
            remap_constant_term(&mut term, &maps)?;

            Ok(term)
        })
        .collect::<Result<Vec<_>, InterfaceValidationError>>()?;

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

fn remap_constant_value(
    value: &mut InterfaceConstantValue,
    maps: &RecordMaps,
) -> Result<(), InterfaceValidationError> {
    value.ty = maps.type_id(value.ty)?;

    match &mut value.kind {
        InterfaceConstantValueKind::NullablePresent(value) => {
            *value = maps.constant_value_id(*value)?;
        }
        InterfaceConstantValueKind::Tuple(values) | InterfaceConstantValueKind::Array(values) => {
            remap_constant_value_ids(Arc::make_mut(values), maps)?;
        }
        InterfaceConstantValueKind::Product(fields) => {
            remap_constant_value_fields(Arc::make_mut(fields), maps)?;
        }
        InterfaceConstantValueKind::Union { fields, .. } => {
            remap_constant_value_fields(Arc::make_mut(fields), maps)?;
        }
        InterfaceConstantValueKind::Boolean(_)
        | InterfaceConstantValueKind::Character(_)
        | InterfaceConstantValueKind::Integer(_)
        | InterfaceConstantValueKind::Real(_)
        | InterfaceConstantValueKind::Complex { .. }
        | InterfaceConstantValueKind::String(_)
        | InterfaceConstantValueKind::Unit
        | InterfaceConstantValueKind::NullableAbsent => {}
    }

    Ok(())
}

fn remap_constant_term(
    term: &mut InterfaceConstantTerm,
    maps: &RecordMaps,
) -> Result<(), InterfaceValidationError> {
    match term {
        InterfaceConstantTerm::Typed { term, ty } => {
            *term = maps.constant_term_id(*term)?;
            *ty = maps.type_id(*ty)?;
        }
        InterfaceConstantTerm::Value(value) => {
            *value = maps.constant_value_id(*value)?;
        }
        InterfaceConstantTerm::Unary { operand, .. } => {
            *operand = maps.constant_term_id(*operand)?;
        }
        InterfaceConstantTerm::RepeatedArray {
            value: left,
            count: right,
        }
        | InterfaceConstantTerm::Binary { left, right, .. } => {
            *left = maps.constant_term_id(*left)?;
            *right = maps.constant_term_id(*right)?;
        }
        InterfaceConstantTerm::Conversion { operand, target } => {
            *operand = maps.constant_term_id(*operand)?;
            *target = maps.type_id(*target)?;
        }
        InterfaceConstantTerm::VariantTest { subject: value, .. }
        | InterfaceConstantTerm::NullablePresent(value) => {
            *value = maps.constant_term_id(*value)?;
        }
        InterfaceConstantTerm::Tuple(values) | InterfaceConstantTerm::Array(values) => {
            remap_constant_term_ids(Arc::make_mut(values), maps)?;
        }
        InterfaceConstantTerm::Product(fields) => {
            remap_constant_term_fields(Arc::make_mut(fields), maps)?;
        }
        InterfaceConstantTerm::Union { fields, .. } => {
            remap_constant_term_fields(Arc::make_mut(fields), maps)?;
        }
        InterfaceConstantTerm::TraitConstant {
            subject,
            application,
            ..
        } => {
            *subject = maps.type_id(*subject)?;
            *application = maps.trait_application_id(*application)?;
        }
        InterfaceConstantTerm::DefinitionApplication {
            substitution,
            selected_implementation,
            ..
        } => {
            *substitution = maps.substitution_id(*substitution)?;

            *selected_implementation = selected_implementation
                .map(|implementation| maps.implementation_instance_id(implementation))
                .transpose()?;
        }
        InterfaceConstantTerm::Call {
            callable,
            selected_implementation,
            arguments,
            implementation_witnesses,
        } => {
            *callable = maps.callable_instance_id(*callable)?;

            *selected_implementation = selected_implementation
                .map(|implementation| maps.implementation_instance_id(implementation))
                .transpose()?;

            for witness in Arc::make_mut(implementation_witnesses) {
                *witness = maps.implementation_instance_id(*witness)?;
            }

            remap_constant_term_ids(Arc::make_mut(arguments), maps)?;
        }
        InterfaceConstantTerm::PredicateCall {
            substitution,
            arguments,
            ..
        } => {
            *substitution = maps.substitution_id(*substitution)?;
            remap_constant_term_ids(Arc::make_mut(arguments), maps)?;
        }
        InterfaceConstantTerm::Projection { subject, kind } => {
            *subject = maps.constant_term_id(*subject)?;

            if let InterfaceConstantProjection::ArrayElement(index) = kind {
                *index = maps.constant_term_id(*index)?;
            }

            if let InterfaceConstantProjection::ArraySlice { lower, upper } = kind {
                for bound in [lower, upper].into_iter().flatten() {
                    *bound = maps.constant_term_id(*bound)?;
                }
            }
        }
        InterfaceConstantTerm::IntegerLiteral { .. }
        | InterfaceConstantTerm::CallableArgument(_)
        | InterfaceConstantTerm::Parameter(_)
        | InterfaceConstantTerm::TargetProperty(_) => {}
    }

    Ok(())
}

fn remap_constant_value_ids(
    ids: &mut [InterfaceConstantValueId],
    maps: &RecordMaps,
) -> Result<(), InterfaceValidationError> {
    for id in ids {
        *id = maps.constant_value_id(*id)?;
    }

    Ok(())
}

fn remap_constant_term_ids(
    ids: &mut [InterfaceConstantTermId],
    maps: &RecordMaps,
) -> Result<(), InterfaceValidationError> {
    for id in ids {
        *id = maps.constant_term_id(*id)?;
    }

    Ok(())
}

fn remap_constant_value_fields(
    fields: &mut [bray_symbols::ConstantField<
        crate::InterfaceSymbolReference,
        InterfaceConstantValueId,
    >],
    maps: &RecordMaps,
) -> Result<(), InterfaceValidationError> {
    for field in fields {
        // Field identity remains unchanged while the selected record ID is remapped.
        let identity = field.field().clone();

        *field =
            bray_symbols::ConstantField::new(identity, maps.constant_value_id(*field.value())?);
    }

    Ok(())
}

fn remap_constant_term_fields(
    fields: &mut [bray_symbols::ConstantField<
        crate::InterfaceSymbolReference,
        InterfaceConstantTermId,
    >],
    maps: &RecordMaps,
) -> Result<(), InterfaceValidationError> {
    for field in fields {
        // Field identity remains unchanged while the selected record ID is remapped.
        let identity = field.field().clone();

        *field = bray_symbols::ConstantField::new(identity, maps.constant_term_id(*field.value())?);
    }

    Ok(())
}
