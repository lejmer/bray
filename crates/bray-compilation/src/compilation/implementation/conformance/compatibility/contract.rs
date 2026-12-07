use bray_binder::SymbolQueryProvider;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableContractClause, CallableContractSet, CallableContractsQuery, CallablePhaseBehavior, CallableSignatureQuery,
    CallableSymbolId, GenericSubstitutionId, SymbolQueryRequest, TraitApplicationId,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

use super::check::resolve_query;
use super::constraint::substitute_requirement_trait_application;
use super::mismatch::{
    CallableBehaviorComponent, CallableBehaviorPhase, CallableContractClauseCategory, CallableContractMismatch,
    CallableContractSurface,
};
use super::types::{
    dependency_contracts_are_compatible, phase_dependencies_are_compatible, substitute_requirement_type,
};

#[expect(
    clippy::too_many_arguments,
    reason = "callable conformance retains subject, trait application, substitution, requirement and fulfillment identities"
)]
pub(super) fn callable_contract_mismatch(
    values: &bray_symbols::SemanticValueStore,
    subject: bray_symbols::TypeId,
    binding_context: &CompilationBindingContext<'_>,
    trait_application: TraitApplicationId,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: CallableSymbolId,
    fulfillment: CallableSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<CallableContractMismatch>, FactQueryError> {
    let signature = resolve_query!(binding_context, diagnostics, CallableSignatureQuery, requirement);

    let input_count = signature.value().parameters().len() + usize::from(signature.value().receiver().is_some());

    let requirement = resolve_query!(binding_context, diagnostics, CallableContractsQuery, requirement);

    let fulfillment = resolve_query!(binding_context, diagnostics, CallableContractsQuery, fulfillment);

    contract_set_mismatch(
        values,
        subject,
        trait_application,
        generic_substitution,
        input_count,
        requirement.value(),
        fulfillment.value(),
    )
}

fn contract_set_mismatch(
    values: &bray_symbols::SemanticValueStore,
    subject: bray_symbols::TypeId,
    trait_application: TraitApplicationId,
    generic_substitution: Option<GenericSubstitutionId>,
    input_count: usize,
    requirement: &CallableContractSet,
    fulfillment: &CallableContractSet,
) -> Result<Option<CallableContractMismatch>, FactQueryError> {
    if let Some(mismatch) = contract_clause_mismatch(
        values,
        subject,
        trait_application,
        generic_substitution,
        input_count,
        requirement.invocation_preconditions(),
        fulfillment.invocation_preconditions(),
        CallableContractSurface::InvocationPreconditions,
    )? {
        return Ok(Some(mismatch));
    }

    if let Some(mismatch) = contract_clause_mismatch(
        values,
        subject,
        trait_application,
        generic_substitution,
        input_count,
        requirement.static_constraints(),
        fulfillment.static_constraints(),
        CallableContractSurface::StaticConstraints,
    )? {
        return Ok(Some(mismatch));
    }

    if let Some(mismatch) = contract_clause_mismatch(
        values,
        subject,
        trait_application,
        generic_substitution,
        input_count,
        requirement.normal_completion_postconditions(),
        fulfillment.normal_completion_postconditions(),
        CallableContractSurface::CompletionPostconditions,
    )? {
        return Ok(Some(mismatch));
    }

    if let Some(component) = phase_behavior_mismatch(
        values,
        trait_application,
        generic_substitution,
        requirement.invocation_behavior(),
        fulfillment.invocation_behavior(),
    )? {
        return Ok(Some(CallableContractMismatch::Behavior {
            phase: CallableBehaviorPhase::Invocation,
            component,
        }));
    }

    match (
        requirement.deferred_execution_behavior(),
        fulfillment.deferred_execution_behavior(),
    ) {
        (Some(requirement), Some(fulfillment)) => {
            Ok(
                phase_behavior_mismatch(values, trait_application, generic_substitution, requirement, fulfillment)?
                    .map(|component| CallableContractMismatch::Behavior {
                        phase: CallableBehaviorPhase::DeferredExecution,
                        component,
                    }),
            )
        }
        (None, None) => Ok(None),
        _ => Ok(Some(CallableContractMismatch::DeferredExecutionPresence)),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "clause conformance retains semantic substitution, input count, paired clauses, and contract surface"
)]
fn contract_clause_mismatch(
    values: &bray_symbols::SemanticValueStore,
    subject: bray_symbols::TypeId,
    trait_application: TraitApplicationId,
    generic_substitution: Option<GenericSubstitutionId>,
    input_count: usize,
    requirement: &[CallableContractClause],
    fulfillment: &[CallableContractClause],
    surface: CallableContractSurface,
) -> Result<Option<CallableContractMismatch>, FactQueryError> {
    if requirement.len() != fulfillment.len() {
        return Ok(Some(CallableContractMismatch::ClauseCount {
            surface,
            required: requirement.len(),
            provided: fulfillment.len(),
        }));
    }

    for (index, (requirement, fulfillment)) in requirement.iter().zip(fulfillment).enumerate() {
        if requirement.ordinal() != fulfillment.ordinal() {
            return Ok(Some(CallableContractMismatch::ClauseOrdinal { surface, index }));
        }

        if requirement.kind() != fulfillment.kind() {
            return Ok(Some(CallableContractMismatch::ClauseKind { surface, index }));
        }

        let mismatch = match (requirement.value(), fulfillment.value()) {
            (
                bray_symbols::CallableContractClauseValue::Predicate(requirement),
                bray_symbols::CallableContractClauseValue::Predicate(fulfillment),
            ) => {
                if requirement.is_trusted() != fulfillment.is_trusted()
                    || (requirement.is_trusted()
                        && !trusted_predicates_are_compatible(
                            values,
                            subject,
                            trait_application,
                            generic_substitution,
                            input_count,
                            requirement,
                            fulfillment,
                        )?)
                {
                    Some(CallableContractMismatch::PredicateCondition { surface, index })
                } else {
                    (!dependency_contracts_are_compatible(
                        values,
                        trait_application,
                        generic_substitution,
                        requirement.dependency_contract(),
                        fulfillment.dependency_contract(),
                    )?)
                    .then_some(CallableContractMismatch::PredicateDependencies { surface, index })
                }
            }
            (
                bray_symbols::CallableContractClauseValue::TraitSatisfaction {
                    subject: requirement_subject,
                    application: requirement_application,
                },
                bray_symbols::CallableContractClauseValue::TraitSatisfaction {
                    subject: fulfillment_subject,
                    application: fulfillment_application,
                },
            ) => (!(substitute_requirement_type(
                values,
                subject,
                trait_application,
                generic_substitution,
                requirement_subject,
            )? == fulfillment_subject
                && substitute_requirement_trait_application(
                    values,
                    trait_application,
                    generic_substitution,
                    requirement_application,
                )? == fulfillment_application))
                .then_some(CallableContractMismatch::TraitSatisfaction { surface, index }),
            (required, provided) => Some(CallableContractMismatch::ClauseCategory {
                surface,
                index,
                required: callable_clause_category(&required),
                provided: callable_clause_category(&provided),
            }),
        };

        if mismatch.is_some() {
            return Ok(mismatch);
        }
    }

    Ok(None)
}

fn trusted_predicates_are_compatible(
    values: &bray_symbols::SemanticValueStore,
    subject: bray_symbols::TypeId,
    trait_application: TraitApplicationId,
    generic_substitution: Option<GenericSubstitutionId>,
    input_count: usize,
    requirement: bray_symbols::PredicateSemanticSummary,
    fulfillment: bray_symbols::PredicateSemanticSummary,
) -> Result<bool, FactQueryError> {
    let (Some(required), Some(provided)) = (requirement.condition(), fulfillment.condition()) else {
        return Ok(false);
    };

    let application = values.trait_application_data(trait_application);
    let required = values.substitute_constant_term(required, application.substitution())?;

    let required = match generic_substitution {
        Some(substitution) => values.substitute_constant_term(required, substitution)?,
        None => required,
    };

    let required = bray_checker::execution_condition_from_type_term(values, required, input_count)?;

    let required = bray_checker::map_execution_condition_references(
        &required,
        &|substitution| {
            values.substitute_contextual_self_in_substitution(
                substitution,
                bray_symbols::SelfTypeContext::Trait(application.definition()),
                subject,
            )
        },
        &|place| {
            Ok(bray_checker::ExecutionCondition::new(
                bray_checker::ExecutionConditionKind::Input(place.clone()),
            ))
        },
        &|value| Ok(std::sync::Arc::clone(value)),
        &mut |callable, implementation, witnesses, operands, returned| {
            Ok(bray_checker::ExecutionCondition::new(
                bray_checker::ExecutionConditionKind::Call(
                    callable,
                    implementation,
                    witnesses.into(),
                    operands.into(),
                    returned
                        .map(|returned| {
                            returned.map(values, |ty| {
                                values.substitute_contextual_self(
                                    ty,
                                    bray_symbols::SelfTypeContext::Trait(application.definition()),
                                    subject,
                                )
                            })
                        })
                        .transpose()?,
                ),
            ))
        },
    )?;

    let provided = bray_checker::execution_condition_from_type_term(values, provided, input_count)?;

    Ok(required != bray_checker::ExecutionCondition::unknown() && required == provided)
}

fn phase_behavior_mismatch(
    values: &bray_symbols::SemanticValueStore,
    trait_application: TraitApplicationId,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: &CallablePhaseBehavior,
    fulfillment: &CallablePhaseBehavior,
) -> Result<Option<CallableBehaviorComponent>, FactQueryError> {
    if requirement.effects() != fulfillment.effects() {
        return Ok(Some(CallableBehaviorComponent::Effects));
    }

    if requirement.capabilities() != fulfillment.capabilities() {
        return Ok(Some(CallableBehaviorComponent::Capabilities));
    }

    if fulfillment.trusted_capabilities().iter().any(|provided| {
        !requirement
            .trusted_capabilities()
            .iter()
            .any(|required| required.capability() == provided.capability())
    }) {
        return Ok(Some(CallableBehaviorComponent::TrustedCapabilities));
    }

    if requirement.execution_requirements() != fulfillment.execution_requirements() {
        return Ok(Some(CallableBehaviorComponent::ExecutionRequirements));
    }

    if requirement.lifecycle_obligations() != fulfillment.lifecycle_obligations() {
        return Ok(Some(CallableBehaviorComponent::LifecycleObligations));
    }

    let dependencies_match = phase_dependencies_are_compatible(
        values,
        trait_application,
        generic_substitution,
        requirement.dependency_contract(),
        fulfillment.dependency_contract(),
    )?;

    Ok((!dependencies_match).then_some(CallableBehaviorComponent::Dependencies))
}

const fn callable_clause_category(value: &bray_symbols::CallableContractClauseValue) -> CallableContractClauseCategory {
    match value {
        bray_symbols::CallableContractClauseValue::Predicate(_) => CallableContractClauseCategory::Predicate,
        bray_symbols::CallableContractClauseValue::TraitSatisfaction { .. } => {
            CallableContractClauseCategory::TraitSatisfaction
        }
    }
}
