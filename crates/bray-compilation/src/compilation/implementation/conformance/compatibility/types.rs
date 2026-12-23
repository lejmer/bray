use bray_symbols::{GenericArgument, GenericSubstitutionId, TypeData, TypeExpressionTemplate, TypeId};

use super::check::CompatibilityContext;
use crate::fact::FactQueryError;

pub(super) fn type_templates_are_compatible(
    context: &CompatibilityContext<'_, '_>,
    fulfillment_context: Option<bray_symbols::SelfTypeContext>,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: &TypeExpressionTemplate,
    fulfillment: &TypeExpressionTemplate,
) -> Result<bool, FactQueryError> {
    let values = context.values;
    let subject = context.subject;
    let type_bindings = context.type_bindings;

    let normalized_fulfillment;

    let fulfillment = match (fulfillment, fulfillment_context) {
        (TypeExpressionTemplate::Resolved(ty), Some(context)) => {
            normalized_fulfillment = TypeExpressionTemplate::Resolved(
                values
                    .substitute_contextual_self(*ty, context, subject)
                    .map_err(FactQueryError::SemanticValueStore)?,
            );

            &normalized_fulfillment
        }
        _ => fulfillment,
    };

    match requirement {
        TypeExpressionTemplate::Resolved(requirement) => {
            let requirement = substitute_requirement_type(context, generic_substitution, *requirement)?;

            let requirement_data = values.type_data(requirement);

            if let TypeData::Named {
                definition: required_definition,
                substitution: required_substitution,
            } = requirement_data
            {
                let Some(fulfillment) = fulfillment.resolved_type() else {
                    return Ok(false);
                };

                let fulfillment_data = values.type_data(fulfillment);

                let TypeData::Named {
                    definition: provided_definition,
                    substitution: provided_substitution,
                } = fulfillment_data
                else {
                    return Ok(false);
                };

                if required_definition != provided_definition {
                    return Ok(false);
                }

                let required = values.generic_substitution_data(*required_substitution);
                let provided = values.generic_substitution_data(*provided_substitution);

                if required.bindings().len() != provided.bindings().len() {
                    return Ok(false);
                }

                for (required, provided) in required.bindings().iter().zip(provided.bindings()) {
                    match (required.argument(), provided.argument()) {
                        (GenericArgument::Type(required), GenericArgument::Type(provided)) => {
                            if !type_templates_are_compatible(
                                context,
                                fulfillment_context,
                                generic_substitution,
                                &TypeExpressionTemplate::Resolved(required),
                                &TypeExpressionTemplate::Resolved(provided),
                            )? {
                                return Ok(false);
                            }
                        }
                        (required, provided) if required == provided => {}
                        _ => return Ok(false),
                    }
                }

                return Ok(true);
            }

            if let TypeData::Nullable(requirement) = requirement_data {
                let Some(fulfillment) = fulfillment.resolved_type() else {
                    return Ok(false);
                };

                let fulfillment_data = values.type_data(fulfillment);

                let TypeData::Nullable(fulfillment) = fulfillment_data else {
                    return Ok(false);
                };

                return type_templates_are_compatible(
                    context,
                    fulfillment_context,
                    generic_substitution,
                    &TypeExpressionTemplate::Resolved(*requirement),
                    &TypeExpressionTemplate::Resolved(*fulfillment),
                );
            }

            if let TypeData::Borrow { kind: requirement_kind, target: requirement } = requirement_data {
                let Some(fulfillment) = fulfillment.resolved_type() else {
                    return Ok(false);
                };

                let fulfillment_data = values.type_data(fulfillment);

                let TypeData::Borrow { kind: fulfillment_kind, target: fulfillment } = fulfillment_data else {
                    return Ok(false);
                };

                if requirement_kind != fulfillment_kind {
                    return Ok(false);
                }

                return type_templates_are_compatible(
                    context,
                    fulfillment_context,
                    generic_substitution,
                    &TypeExpressionTemplate::Resolved(*requirement),
                    &TypeExpressionTemplate::Resolved(*fulfillment),
                );
            }

            if let TypeData::TypeValuedMemberProjection { subject: owner, application, member } = requirement_data
                && *owner == subject
                && *application == context.trait_application
                // A trait refinement gives the member no type of its own, so it names the same one.
                && let Some(bound) = type_bindings.get(member)
            {
                return type_templates_are_compatible(
                    context,
                    fulfillment_context,
                    generic_substitution,
                    bound,
                    fulfillment,
                );
            }

            // A member of another type, such as the cursor of a field, names the same type only as the same member.
            Ok(fulfillment.resolved_type() == Some(requirement))
        }
        TypeExpressionTemplate::TypeValuedMemberProjection { subject: owner, member, .. } => {
            let owner = match owner.resolved_type() {
                Some(owner) => Some(substitute_requirement_type(context, generic_substitution, owner)?),
                None => None,
            };

            if owner != Some(subject) {
                return Ok(requirement == fulfillment);
            }

            let Some(requirement) = type_bindings.get(member) else {
                return Ok(false);
            };

            type_templates_are_compatible(context, fulfillment_context, generic_substitution, requirement, fulfillment)
        }
        TypeExpressionTemplate::Nullable(requirement) => nullable_templates_are_compatible(
            context,
            fulfillment_context,
            generic_substitution,
            requirement,
            fulfillment,
        ),
        _ => Ok(requirement == fulfillment),
    }
}

fn nullable_templates_are_compatible(
    context: &CompatibilityContext<'_, '_>,
    fulfillment_context: Option<bray_symbols::SelfTypeContext>,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: &TypeExpressionTemplate,
    fulfillment: &TypeExpressionTemplate,
) -> Result<bool, FactQueryError> {
    let values = context.values;

    match fulfillment {
        TypeExpressionTemplate::Nullable(fulfillment) => {
            type_templates_are_compatible(context, fulfillment_context, generic_substitution, requirement, fulfillment)
        }
        TypeExpressionTemplate::Resolved(fulfillment) => {
            let data = values.type_data(*fulfillment);

            let TypeData::Nullable(fulfillment) = data else {
                return Ok(false);
            };

            type_templates_are_compatible(
                context,
                fulfillment_context,
                generic_substitution,
                requirement,
                &TypeExpressionTemplate::Resolved(*fulfillment),
            )
        }
        _ => Ok(false),
    }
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
