use std::collections::BTreeMap;

use bray_bound_tree::CheckedTemplateKind;
use bray_symbols::{PredicateDefinitionState, SymbolKind, SymbolOrdinal};

use super::surface::{local_symbol, validate_symbol_kind};
use crate::{
    InterfaceDeclarationTemplate, InterfacePredicateDefinition, InterfaceSemantics, InterfaceValidationError,
    PackageInterfaceSurface,
};

pub(crate) fn validate_predicate_definition(
    definition: &InterfacePredicateDefinition,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    let signature = definition.signature();
    let owner = signature.owner();
    let owner_id = local_symbol(&owner)?;
    let owner_kind = validate_symbol_kind(&owner, surface)?;

    let is_valid = match definition.state() {
        PredicateDefinitionState::Defined(_) => {
            !signature.is_trusted()
                && matches!(
                    owner_kind,
                    SymbolKind::Predicate | SymbolKind::TraitPredicateMember | SymbolKind::TraitPredicateFulfillment
                )
        }
        PredicateDefinitionState::Required => owner_kind == SymbolKind::TraitPredicateMember,
        PredicateDefinitionState::OpaqueTrusted => signature.is_trusted() && owner_kind == SymbolKind::Predicate,
        PredicateDefinitionState::Error => false,
    };

    let expected = super::surface::relationship_members(
        surface,
        owner_id,
        bray_symbols::SymbolRelationshipKind::PredicateParameter,
        SymbolKind::PredicateParameter,
    );

    if !is_valid
        || !signature
            .parameters()
            .iter()
            .map(|parameter| parameter.parameter())
            .eq(expected)
    {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    for parameter in signature.parameters() {
        super::surface::validate_owned_parameter(
            &owner,
            &parameter.parameter(),
            SymbolKind::PredicateParameter,
            surface,
        )?;
    }

    Ok(())
}

pub(crate) fn validate_predicate_template(
    template: &InterfaceDeclarationTemplate,
) -> Result<bool, InterfaceValidationError> {
    if template.kind() != CheckedTemplateKind::PredicateDefinition {
        return Ok(false);
    }

    if template.ordinal() != SymbolOrdinal::new(0) {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    Ok(true)
}

pub(crate) fn validate_predicate_template_count(
    definition: &InterfacePredicateDefinition,
    actual: usize,
) -> Result<(), InterfaceValidationError> {
    let expected = usize::from(matches!(definition.state(), PredicateDefinitionState::Defined(_)));

    if actual != expected {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    Ok(())
}

pub(super) fn validate_predicate_templates(semantics: &InterfaceSemantics) -> Result<(), InterfaceValidationError> {
    let mut template_counts = BTreeMap::new();

    for template in &*semantics.declaration_templates {
        if validate_predicate_template(template)? {
            *template_counts.entry(template.owner()).or_insert(0_usize) += 1;
        }
    }

    for definition in &*semantics.predicate_definitions {
        let actual = template_counts.remove(&definition.signature().owner()).unwrap_or(0);

        validate_predicate_template_count(definition, actual)?;
    }

    if !template_counts.is_empty() {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Declaration,
        ));
    }

    Ok(())
}
