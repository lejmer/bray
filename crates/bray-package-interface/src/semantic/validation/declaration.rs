use std::collections::BTreeMap;

use bray_bound_tree::CheckedTemplateKind;
use bray_symbols::{PredicateDefinitionState, SymbolKind, SymbolOrdinal};

use super::lookup::declaration_subject;
use super::surface::{local_symbol, validate_symbol_kind};
use crate::semantic::codec::{broken_declaration_rule, broken_template_rule};
use crate::{
    InterfaceDeclarationTemplate, InterfacePredicateDefinition, InterfaceSemantics, InterfaceValidationError,
    PackageInterfaceSurface,
};
use bray_diagnostics::{DiagnosticInterfaceDeclarationRule as Rule, DiagnosticInterfaceTemplateRule as TemplateRule};

pub(crate) fn validate_predicate_definition(
    definition: &InterfacePredicateDefinition,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    let signature = definition.signature();
    let owner = signature.owner();
    let owner_id = local_symbol(&owner)?;
    let owner_kind = validate_symbol_kind(&owner, surface)?;

    let (trusted, owner_admitted) = match definition.state() {
        PredicateDefinitionState::Defined(_) => (
            false,
            matches!(
                owner_kind,
                SymbolKind::Predicate | SymbolKind::TraitPredicateMember | SymbolKind::TraitPredicateFulfillment
            ),
        ),
        PredicateDefinitionState::Required => (signature.is_trusted(), owner_kind == SymbolKind::TraitPredicateMember),
        PredicateDefinitionState::OpaqueTrusted => (true, owner_kind == SymbolKind::Predicate),
        PredicateDefinitionState::Error => {
            return Err(broken_declaration_rule(
                Rule::PredicateDefinitionRecovered,
                declaration_subject(&owner),
            ));
        }
    };

    match (signature.is_trusted(), trusted) {
        (true, false) => {
            return Err(broken_declaration_rule(
                Rule::PredicateDefinitionTrusted,
                declaration_subject(&owner),
            ));
        }
        (false, true) => {
            return Err(broken_declaration_rule(
                Rule::PredicateDefinitionUntrusted,
                declaration_subject(&owner),
            ));
        }
        (true, true) | (false, false) => {}
    }

    if !owner_admitted {
        return Err(broken_declaration_rule(
            Rule::PredicateDefinitionOwnerKind,
            declaration_subject(&owner),
        ));
    }

    let expected = super::surface::relationship_members(
        surface,
        owner_id,
        bray_symbols::SymbolRelationshipKind::PredicateParameter,
        SymbolKind::PredicateParameter,
    );

    if !signature
        .parameters()
        .iter()
        .map(|parameter| parameter.parameter())
        .eq(expected)
    {
        return Err(broken_declaration_rule(
            Rule::PredicateParametersMismatch,
            declaration_subject(&owner),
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
        return Err(broken_template_rule(
            TemplateRule::PredicateTemplateOrdinal,
            declaration_subject(template.owner()),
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
        return Err(broken_template_rule(
            TemplateRule::PredicateTemplateCount,
            declaration_subject(&definition.signature().owner()),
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

    if let Some(owner) = template_counts.keys().next() {
        return Err(broken_template_rule(
            TemplateRule::TemplateWithoutPredicate,
            declaration_subject(owner),
        ));
    }

    Ok(())
}
