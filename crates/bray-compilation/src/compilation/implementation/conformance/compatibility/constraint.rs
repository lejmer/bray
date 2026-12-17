use bray_symbols::{
    CheckedConstraintKind, GenericConstraintSet, GenericSubstitutionId, SemanticValueStore, TraitApplicationId,
};

use crate::fact::FactQueryError;

use super::check::CompatibilityContext;
use super::contract::substitute_requirement_term;
use super::mismatch::{ConstraintCategory, GenericConstraintMismatch};
use super::types::substitute_requirement_type;

pub(super) fn constraints_are_compatible(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: GenericSubstitutionId,
    requirement: &GenericConstraintSet,
    fulfillment: &GenericConstraintSet,
) -> Result<Option<GenericConstraintMismatch>, FactQueryError> {
    let values = context.values;
    let trait_application = context.trait_application;

    if requirement.constraints().len() != fulfillment.constraints().len() {
        return Ok(Some(GenericConstraintMismatch::Count {
            required: requirement.constraints().len(),
            provided: fulfillment.constraints().len(),
        }));
    }

    for (index, (requirement, fulfillment)) in
        requirement.constraints().iter().zip(fulfillment.constraints()).enumerate()
    {
        if requirement.ordinal() != fulfillment.ordinal() {
            return Ok(Some(GenericConstraintMismatch::Ordinal { index }));
        }

        let mismatch = match (requirement.kind(), fulfillment.kind()) {
            (CheckedConstraintKind::Predicate(requirement), CheckedConstraintKind::Predicate(fulfillment)) => {
                (!predicate_constraints_are_compatible(context, generic_substitution, requirement, fulfillment)?)
                    .then_some(GenericConstraintMismatch::Predicate { index })
            }
            (
                CheckedConstraintKind::TraitSatisfaction {
                    subject: requirement_subject,
                    application: requirement_application,
                },
                CheckedConstraintKind::TraitSatisfaction {
                    subject: fulfillment_subject,
                    application: fulfillment_application,
                },
            ) => (!(substitute_requirement_type(context, Some(generic_substitution), requirement_subject)?
                == fulfillment_subject
                && substitute_requirement_trait_application(
                    values,
                    trait_application,
                    Some(generic_substitution),
                    requirement_application,
                )? == fulfillment_application))
                .then_some(GenericConstraintMismatch::TraitSatisfaction { index }),
            (
                CheckedConstraintKind::TypeEquality { left: required_left, right: required_right },
                CheckedConstraintKind::TypeEquality { left: provided_left, right: provided_right },
            ) => (!(substitute_requirement_type(context, Some(generic_substitution), required_left)? == provided_left
                && substitute_requirement_type(context, Some(generic_substitution), required_right)?
                    == provided_right))
                .then_some(GenericConstraintMismatch::TypeEquality { index }),
            (
                CheckedConstraintKind::Condition { condition: required, subject: required_subject },
                CheckedConstraintKind::Condition { condition: provided, subject: provided_subject },
            ) => (!(required == provided
                && substitute_requirement_type(context, Some(generic_substitution), required_subject)?
                    == provided_subject))
                .then_some(GenericConstraintMismatch::Condition { index }),
            (requirement, fulfillment) => Some(GenericConstraintMismatch::Category {
                index,
                required: constraint_category(&requirement),
                provided: constraint_category(&fulfillment),
            }),
        };

        if mismatch.is_some() {
            return Ok(mismatch);
        }
    }

    Ok(None)
}

const fn constraint_category(kind: &CheckedConstraintKind) -> ConstraintCategory {
    match kind {
        CheckedConstraintKind::Predicate(_) => ConstraintCategory::Predicate,
        CheckedConstraintKind::TraitSatisfaction { .. } => ConstraintCategory::TraitSatisfaction,
        CheckedConstraintKind::TypeEquality { .. } => ConstraintCategory::TypeEquality,
        CheckedConstraintKind::Condition { .. } => ConstraintCategory::Condition,
    }
}

/// Whether the implementation member's predicate constraint states the trait member's condition.
fn predicate_constraints_are_compatible(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: GenericSubstitutionId,
    requirement: bray_symbols::PredicateSemanticSummary,
    fulfillment: bray_symbols::PredicateSemanticSummary,
) -> Result<bool, FactQueryError> {
    let (Some(required), Some(provided)) = (requirement.condition(), fulfillment.condition()) else {
        return Ok(false);
    };

    let required = substitute_requirement_term(context, Some(generic_substitution), context.subject, required)?;

    Ok(required == provided && requirement.domain() == fulfillment.domain())
}

pub(super) fn substitute_requirement_trait_application(
    values: &SemanticValueStore,
    containing_trait: TraitApplicationId,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: TraitApplicationId,
) -> Result<TraitApplicationId, FactQueryError> {
    let trait_substitution = values.trait_application_data(containing_trait).substitution();

    let requirement = values
        .substitute_trait_application(requirement, trait_substitution)
        .map_err(FactQueryError::SemanticValueStore)?;

    match generic_substitution {
        Some(substitution) => values
            .substitute_trait_application(requirement, substitution)
            .map_err(FactQueryError::SemanticValueStore),
        None => Ok(requirement),
    }
}
