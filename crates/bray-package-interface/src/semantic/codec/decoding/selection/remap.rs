use bray_symbols::SemanticValue;

use super::mapping::RecordMaps;
use super::model::{RecordSet, SelectedRecords};
use crate::semantic::model::{InterfaceCheckedTemplate, InterfaceSemantics, Renumber};
use crate::{InterfaceIds, InterfaceValidationError};

/// Remaps a template's selected values and keeps the slot maps its decoder reads through.
pub(super) fn remap_selected_template_values(
    records: SelectedRecords,
) -> Result<(InterfaceSemantics, crate::ExecutableTemplateSlots), InterfaceValidationError> {
    let slots = RecordMaps::new(&records).template_slots();

    Ok((remap_selected_records(records)?, slots))
}

/// Remaps a checked template together with the values that it refers to.
pub(super) fn remap_selected_checked_template(
    records: SelectedRecords,
    template: &InterfaceCheckedTemplate,
) -> Result<(InterfaceSemantics, InterfaceCheckedTemplate), InterfaceValidationError> {
    let template = template.map_ids(&mut Renumber(&RecordMaps::new(&records)))?;

    Ok((remap_selected_records(records)?, template))
}

pub(super) fn remap_selected_records(records: SelectedRecords) -> Result<InterfaceSemantics, InterfaceValidationError> {
    let maps = RecordMaps::new(&records);

    let substitutions = renumber(records.substitutions, &maps)?;
    let trait_applications = renumber(records.trait_applications, &maps)?;
    let callable_instances = renumber(records.callable_instances, &maps)?;
    let implementation_instances = renumber(records.implementation_instances, &maps)?;
    let types = renumber(records.types, &maps)?;

    let constant_values = renumber(records.constant_values, &maps)?;
    let constant_terms = renumber(records.constant_terms, &maps)?;

    let constraints = renumber(records.constraints, &maps)?;
    let callable_signatures = renumber(records.callable_signatures, &maps)?;
    let callable_contracts = renumber(records.callable_contracts, &maps)?;
    let call_facts = renumber(records.call_facts, &maps)?;
    let type_requirements = renumber(records.type_requirements, &maps)?;
    let trait_refinements = renumber(records.trait_refinements, &maps)?;
    let generic_needs = renumber(records.generic_needs, &maps)?;
    let generic_declarations = records.generic_declarations.into_values();
    let callable_parameter_defaults = records.callable_parameter_defaults.into_values();
    let predicate_definitions = renumber(records.predicate_definitions, &maps)?;
    let declared_types = renumber(records.declared_types, &maps)?;
    let implementations = renumber(records.implementations, &maps)?;
    let coherence = renumber(records.coherence, &maps)?;
    let target_dependencies = renumber(records.target_dependencies, &maps)?;
    let abi_dependencies = renumber(records.abi_dependencies, &maps)?;
    let runtime_requirements = records.runtime_requirements.into_values();
    let type_representations = renumber(records.type_representations, &maps)?;
    let declaration_templates = renumber(records.declaration_templates, &maps)?;

    Ok(InterfaceSemantics::new()
        .with_templates(declaration_templates)
        .with_applications(substitutions, trait_applications, callable_instances, implementation_instances)
        .with_values(types, constant_values, constant_terms)
        .with_contracts(constraints, callable_contracts)
        .with_call_facts(call_facts)
        .with_type_requirements(type_requirements)
        .with_trait_refinements(trait_refinements)
        .with_generic_needs(generic_needs)
        .with_declarations(
            callable_signatures,
            generic_declarations,
            callable_parameter_defaults,
            predicate_definitions,
        )
        .with_declared_types(declared_types)
        .with_type_representations(type_representations)
        .with_implementations(implementations, coherence)
        .with_target_dependencies(target_dependencies, abi_dependencies)
        .with_runtime_requirements(runtime_requirements))
}

fn renumber<T: SemanticValue<InterfaceIds>>(
    records: RecordSet<T>,
    maps: &RecordMaps,
) -> Result<Vec<T::Mapped<InterfaceIds>>, InterfaceValidationError> {
    records.into_values().map(|value| value.map_ids(&mut Renumber(maps))).collect()
}
