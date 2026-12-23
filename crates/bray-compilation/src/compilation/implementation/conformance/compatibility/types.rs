use std::collections::BTreeMap;

use bray_checker::{TypeNormalizer, resolve_type_expression_template};
use bray_symbols::{GenericSubstitutionId, TypeData, TypeExpressionTemplate, TypeId};

use super::check::CompatibilityContext;
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::FactQueryError;

/// Whether a member of an implementation has the type that its trait asks for. Both declarations can write the same type
/// in different ways, such as an array length, `Self` or a type member, so the types they mean are compared.
pub(super) fn type_templates_are_compatible(
    context: &CompatibilityContext<'_, '_>,
    fulfillment_context: Option<bray_symbols::SelfTypeContext>,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: &TypeExpressionTemplate,
    fulfillment: &TypeExpressionTemplate,
) -> Result<bool, FactQueryError> {
    let own_type = |ty: TypeId| match fulfillment_context {
        Some(implementation) => context
            .values
            .substitute_contextual_self(ty, implementation, context.subject)
            .map_err(FactQueryError::SemanticValueStore),
        None => Ok(ty),
    };

    let (Some(requirement), Some(fulfillment)) =
        (computed_type(context, requirement)?, computed_type(context, fulfillment)?)
    else {
        // A constant that can't be computed has an error of its own.
        return Ok(true);
    };

    let requirement = substitute_requirement_type(context, generic_substitution, requirement)?;
    let fulfillment = own_type(fulfillment)?;

    if requirement == fulfillment {
        return Ok(true);
    }

    let members = bound_members(context, own_type)?;
    let requirement = with_bound_members(context, &members, requirement)?;
    let fulfillment = with_bound_members(context, &members, fulfillment)?;

    if requirement == fulfillment {
        return Ok(true);
    }

    // Only an evaluated length says that a named constant and a number are the same.
    let checker = CompilationCheckerContext::new(*context.binding_context);
    let mut normalizer = TypeNormalizer::new(&checker, None);

    let requirement = normalizer.normalize_type(requirement).map_err(FactQueryError::from)?;
    let fulfillment = normalizer.normalize_type(fulfillment).map_err(FactQueryError::from)?;

    // A type member without a valid type has an error of its own.
    let error = context
        .values
        .intern_type(TypeData::Error)
        .map_err(FactQueryError::SemanticValueStore)?;

    Ok(requirement == fulfillment
        || [requirement, fulfillment]
            .iter()
            .any(|ty| context.values.contains_type(*ty, error)))
}

/// Returns the type that a template means, or `None` when it contains a constant with an error.
fn computed_type(
    context: &CompatibilityContext<'_, '_>,
    template: &TypeExpressionTemplate,
) -> Result<Option<TypeId>, FactQueryError> {
    let constants = context.binding_context.compilation().checked_constant_terms(template)?;

    if constants.diagnostics().has_errors() {
        return Ok(None);
    }

    Ok(resolve_type_expression_template(context.values, template, constants.value()))
}

/// Returns the type that the implementation gives each type member of its trait. A trait refinement gives the members no
/// types of its own.
fn bound_members(
    context: &CompatibilityContext<'_, '_>,
    own_type: impl Fn(TypeId) -> Result<TypeId, FactQueryError>,
) -> Result<BTreeMap<TypeId, TypeId>, FactQueryError> {
    let mut members = BTreeMap::new();

    for (member, bound) in context.type_bindings {
        let member = context
            .values
            .intern_type(TypeData::TypeValuedMemberProjection {
                subject: context.subject,
                application: context.trait_application,
                member: *member,
            })
            .map_err(FactQueryError::SemanticValueStore)?;

        if let Some(bound) = computed_type(context, bound)? {
            members.insert(member, own_type(bound)?);
        }
    }

    Ok(members)
}

/// Replaces the type members in a type, also where the type of one member names another, and names each constant of the
/// implementation as the trait does.
fn with_bound_members(
    context: &CompatibilityContext<'_, '_>,
    members: &BTreeMap<TypeId, TypeId>,
    ty: TypeId,
) -> Result<TypeId, FactQueryError> {
    (0..=members.len()).try_fold(ty, |ty, _| {
        context
            .values
            .replace_members(ty, members, context.constant_names)
            .map_err(FactQueryError::SemanticValueStore)
    })
}

pub(super) fn substitute_requirement_type(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: TypeId,
) -> Result<TypeId, FactQueryError> {
    let values = context.values;
    let subject = context.subject;
    let trait_application = context.trait_application;

    let application = values.trait_application_data(trait_application);

    let requirement = values
        .substitute_type(requirement, application.substitution())
        .map_err(FactQueryError::SemanticValueStore)?;

    let requirement = values
        .substitute_contextual_self(
            requirement,
            bray_symbols::SelfTypeContext::Trait(application.definition()),
            subject,
        )
        .map_err(FactQueryError::SemanticValueStore)?;

    match generic_substitution {
        Some(substitution) => values
            .substitute_type(requirement, substitution)
            .map_err(FactQueryError::SemanticValueStore),
        None => Ok(requirement),
    }
}
