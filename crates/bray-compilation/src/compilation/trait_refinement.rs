//! Trait refinements: named trait applications with stronger contracts for some of their callable members.

use std::collections::BTreeMap;

use bray_binder::{BindingQueryContext, BindingQueryError, SymbolQueryProvider};
use bray_symbols::{
    CheckedConstraint, CheckedConstraintKind, RefinedTraitApplicationQuery, SymbolOrdinal, SymbolQueryRequest,
    TraitApplicationId, TraitSymbolId,
};

use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext};

/// Returns the trait application that `refinement` refines, or nothing when it is an ordinary trait.
pub(in crate::compilation) fn refined_trait_application(
    context: &CompilationBindingContext<'_>,
    refinement: TraitSymbolId,
) -> BindingQueryResult<Option<TraitApplicationId>> {
    let template = context.resolve_symbol_query(SymbolQueryRequest::<RefinedTraitApplicationQuery>::new(refinement))?;

    let Some(template) = template.value() else {
        return Ok(None);
    };

    let mut terms = BTreeMap::new();

    for occurrence in template.constant_expressions() {
        let result = context
            .compilation()
            .embedded_constant_term_with_cancellation(occurrence, context.cancellation())
            .map_err(BindingQueryError::Upstream)?;

        terms.insert(occurrence.key(), *result.value());
    }

    let constants = bray_checker::CheckedConstantTerms::try_from_terms(terms)
        .unwrap_or_else(|cause| panic!("checked constant terms must have unique occurrences: {cause:?}"));

    Ok(bray_checker::resolve_trait_application_template(
        context.semantic_values(),
        template,
        &constants,
    ))
}

/// Returns the refined application of an applied trait refinement, or nothing when `application` names an ordinary
/// trait.
pub(in crate::compilation) fn applied_refined_trait_application(
    context: &CompilationBindingContext<'_>,
    application: TraitApplicationId,
) -> BindingQueryResult<Option<TraitApplicationId>> {
    let values = context.semantic_values();
    let data = values.trait_application_data(application);

    let Some(refined) = refined_trait_application(context, data.definition())? else {
        return Ok(None);
    };

    values
        .substitute_trait_application(refined, data.substitution())
        .map(Some)
        .map_err(|error| BindingQueryError::Upstream(crate::fact::FactQueryError::SemanticValueStore(error)))
}

/// Returns the constraints that `constraints` establish because they ask for trait refinements: a type that meets a
/// refinement implements the application that the refinement refines.
///
/// The established constraints take ordinals from `first_ordinal` on, after every declared constraint.
pub(in crate::compilation) fn refined_constraints(
    context: &CompilationBindingContext<'_>,
    constraints: &[CheckedConstraint],
    first_ordinal: u32,
) -> BindingQueryResult<Vec<CheckedConstraint>> {
    let mut refined = Vec::new();

    for constraint in constraints {
        let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
            continue;
        };

        let Some(application) = applied_refined_trait_application(context, application)? else {
            continue;
        };

        let ordinal = first_ordinal
            .checked_add(u32::try_from(refined.len()).expect("a declaration has fewer than 2^32 constraints"))
            .expect("a declaration has fewer than 2^32 constraints");

        refined.push(CheckedConstraint::trait_satisfaction(SymbolOrdinal::new(ordinal), subject, application));
    }

    Ok(refined)
}
