use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableContractClause, CallableContractSet, CallableContractsQuery, CallablePhaseBehavior, CallableSignatureQuery,
    CallableSignatureTemplate, CallableSymbolId, GenericSubstitutionId, ReceiverMode, SelfTypeContext,
    SymbolQueryRequest, TypeData, TypeExpressionTemplate,
};

use crate::compilation::binder::binding_query_error;
use crate::compilation::operation::enclosing_generic_constraints;
use crate::fact::FactQueryError;

use super::check::CompatibilityContext;
use super::check::{fulfillment_self_context, resolve_query};
use super::mismatch::{CallableBehaviorComponent, CallableBehaviorPhase, CallableContractMismatch};

pub(super) fn callable_contract_mismatch(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    requirement: CallableSymbolId,
    fulfillment: CallableSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<CallableContractMismatch>, FactQueryError> {
    let binding_context = context.binding_context;

    let signature = resolve_query!(binding_context, diagnostics, CallableSignatureQuery, requirement);

    let input_count = signature.value().parameters().len() + usize::from(signature.value().receiver().is_some());

    let own_self = fulfillment_self_context(binding_context, fulfillment.into_any())?
        .expect("an implementation member has a `Self`");

    let own_self = context.values.intern_type(bray_symbols::TypeData::ContextualSelf(own_self))?;

    let own = resolve_query!(binding_context, diagnostics, CallableSignatureQuery, fulfillment);

    let limits = input_limits(context, fulfillment, own.value(), input_count)?;

    let stated = signature.value().clauses().required();

    let added = own
        .value()
        .clauses()
        .required()
        .iter()
        .position(|isolation| !stated.contains(isolation));

    let requirement = resolve_query!(binding_context, diagnostics, CallableContractsQuery, requirement);

    let fulfillment = resolve_query!(binding_context, diagnostics, CallableContractsQuery, fulfillment);

    let mismatch = contract_set_mismatch(
        context,
        generic_substitution,
        own_self,
        input_count,
        &limits,
        requirement.value(),
        fulfillment.value(),
    )?;

    // The `isolated(...)` conditions count after the others.
    Ok(mismatch.or_else(|| {
        let index = fulfillment.value().invocation_preconditions().len() + added?;

        Some(CallableContractMismatch::AddedRequirement { index })
    }))
}

/// Returns what the types of the implementation member's inputs say about every value they hold, such as that a `u32`
/// is never negative.
fn input_limits(
    context: &CompatibilityContext<'_, '_>,
    fulfillment: CallableSymbolId,
    signature: &CallableSignatureTemplate,
    input_count: usize,
) -> Result<Vec<bray_checker::ExecutionCondition>, FactQueryError> {
    let values = context.values;
    let available = context.binding_context.compilation().available_compiler_known_symbols();

    let receiver = signature.receiver().map(|receiver| {
        matches!(receiver.mode(), ReceiverMode::Consuming | ReceiverMode::ConsumingMutable).then_some(context.subject)
    });

    let parameters = signature
        .parameter_type_templates(values)
        .map_err(|cause| super::callable::callable_signature_error(fulfillment.into_any(), cause))?
        .into_iter()
        .map(|ty| match ty {
            TypeExpressionTemplate::Resolved(ty) => Some(ty),
            _ => None,
        });

    let mut limits = Vec::new();

    for (position, ty) in (0_u32..).zip(receiver.into_iter().chain(parameters)) {
        let Some(ty) = ty else {
            continue;
        };

        for limit in bray_checker::integer_input_limits(values, available, ty, position)? {
            limits.push(bray_checker::execution_condition_from_type_term(values, limit, input_count)?);
        }
    }

    Ok(limits)
}

fn contract_set_mismatch(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    own_self: bray_symbols::TypeId,
    input_count: usize,
    limits: &[bray_checker::ExecutionCondition],
    requirement: &CallableContractSet,
    fulfillment: &CallableContractSet,
) -> Result<Option<CallableContractMismatch>, FactQueryError> {
    // An implementation member promises what the trait member promises, so only what it asks of its callers and what
    // it ends need a check here. Its body is proven against the promises.
    if let Some(index) = added_requirement(
        context,
        generic_substitution,
        own_self,
        input_count,
        limits,
        requirement.invocation_preconditions(),
        fulfillment.invocation_preconditions(),
    )? {
        return Ok(Some(CallableContractMismatch::AddedRequirement { index }));
    }

    if let Some(index) = hidden_end(context, input_count, requirement, fulfillment)? {
        return Ok(Some(CallableContractMismatch::HiddenEnd { index }));
    }

    if let Some(component) =
        phase_behavior_mismatch(requirement.invocation_behavior(), fulfillment.invocation_behavior())
    {
        return Ok(Some(CallableContractMismatch::Behavior {
            phase: CallableBehaviorPhase::Invocation,
            component,
        }));
    }

    match (
        requirement.deferred_execution_behavior(),
        fulfillment.deferred_execution_behavior(),
    ) {
        (Some(requirement), Some(fulfillment)) => Ok(phase_behavior_mismatch(requirement, fulfillment).map(
            |component| CallableContractMismatch::Behavior {
                phase: CallableBehaviorPhase::DeferredExecution,
                component,
            },
        )),
        (None, None) => Ok(None),
        _ => Ok(Some(CallableContractMismatch::DeferredExecutionPresence)),
    }
}

/// Returns the position of the first promise of the implementation member that ends a trusted condition which the trait
/// member requires, when the trait member doesn't say so. A caller of the trait member would still rely on the condition.
fn hidden_end(
    context: &CompatibilityContext<'_, '_>,
    input_count: usize,
    requirement: &CallableContractSet,
    fulfillment: &CallableContractSet,
) -> Result<Option<usize>, FactQueryError> {
    let stated = |clauses: &[CallableContractClause]| {
        clauses
            .iter()
            .map(|clause| match clause.predicate().and_then(|predicate| predicate.condition()) {
                Some(condition) => {
                    bray_checker::execution_condition_from_type_term(context.values, condition, input_count)
                }
                None => Ok(bray_checker::ExecutionCondition::unknown()),
            })
            .collect::<Result<Vec<_>, _>>()
    };

    let checker = context
        .binding_context
        .compilation()
        .checker_context(context.binding_context.cancellation())?;

    Ok(bray_checker::hidden_end(
        &checker,
        &stated(requirement.invocation_preconditions())?,
        &stated(fulfillment.normal_completion_postconditions())?,
        &stated(requirement.normal_completion_postconditions())?,
    ))
}

/// Returns the position of the first requirement of the implementation member that asks more of its callers than the
/// trait member does. An asserted requirement asks nothing of them. An ordinary one asks nothing more where the trait
/// member's ordinary requirements, written for the implementation, establish it together with the `limits` of the
/// input types.
fn added_requirement(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    own_self: bray_symbols::TypeId,
    input_count: usize,
    limits: &[bray_checker::ExecutionCondition],
    requirement: &[CallableContractClause],
    fulfillment: &[CallableContractClause],
) -> Result<Option<usize>, FactQueryError> {
    let mut established = None;

    for (index, provided) in fulfillment.iter().enumerate() {
        let Some(provided) = provided.predicate() else {
            return Ok(Some(index));
        };

        if provided.assertion().is_some() {
            continue;
        }

        let asks_nothing_more = if provided.is_trusted() {
            trusted_requirement_is_stated(context, generic_substitution, input_count, requirement, provided)?
        } else {
            let established = match &mut established {
                Some(established) => established,
                None => {
                    let mut conditions =
                        established_requirements(context, generic_substitution, own_self, input_count, requirement)?;

                    conditions.extend_from_slice(limits);

                    established.insert(conditions)
                }
            };

            match provided.condition() {
                Some(condition) => {
                    let condition =
                        bray_checker::execution_condition_from_type_term(context.values, condition, input_count)?;

                    bray_checker::execution_condition_follows(&condition, established) || {
                        let known = with_named_facts(context, own_self, established, &condition)?;

                        bray_checker::execution_condition_follows(&condition, &known)
                    }
                }
                None => false,
            }
        };

        if !asks_nothing_more {
            return Ok(Some(index));
        }
    }

    Ok(None)
}

/// Returns what is established together with what the traits' predicates, constants and functions mean that it or
/// `condition` names.
fn with_named_facts(
    context: &CompatibilityContext<'_, '_>,
    own_self: bray_symbols::TypeId,
    established: &[bray_checker::ExecutionCondition],
    condition: &bray_checker::ExecutionCondition,
) -> Result<Vec<bray_checker::ExecutionCondition>, FactQueryError> {
    let mut known = established.to_vec();

    known.push(condition.clone());

    // A trait refinement compares its own members with those of the refined trait.
    let TypeData::ContextualSelf(owner) = context.values.type_data(own_self) else {
        panic!("a compared member has the `Self` of its implementation or refinement: {own_self:?}");
    };

    // The declaration around the member reports the errors in its constraints.
    let constraints =
        enclosing_generic_constraints(context.binding_context, owner.symbol(), &mut DiagnosticBag::new())?
            .iter()
            .map(|constraint| constraint.kind())
            .collect::<Vec<_>>();

    let meanings = context.binding_context.compilation().named_facts(
        &known,
        &constraints,
        context.binding_context.cancellation(),
    )?;

    // The condition itself is what a proof has to find.
    known.pop();
    known.extend(meanings);

    Ok(known)
}

/// Returns the conditions that the trait member's callers establish, written for the implementation member.
fn established_requirements(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    own_self: bray_symbols::TypeId,
    input_count: usize,
    requirement: &[CallableContractClause],
) -> Result<Vec<bray_checker::ExecutionCondition>, FactQueryError> {
    let mut established = Vec::new();

    for required in requirement {
        let Some(required) = required.predicate() else {
            continue;
        };

        let Some(condition) = required
            .condition()
            .filter(|_| !required.is_trusted() && required.assertion().is_none())
        else {
            continue;
        };

        let condition = substitute_requirement_term(context, generic_substitution, own_self, condition)?;

        established.push(bray_checker::execution_condition_from_type_term(
            context.values,
            condition,
            input_count,
        )?);
    }

    Ok(established)
}

/// Whether the trait member states the implementation member's trusted requirement `provided`.
fn trusted_requirement_is_stated(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    input_count: usize,
    requirement: &[CallableContractClause],
    provided: bray_symbols::PredicateSemanticSummary,
) -> Result<bool, FactQueryError> {
    for required in requirement {
        let Some(required) = required.predicate().filter(|required| required.is_trusted()) else {
            continue;
        };

        if trusted_predicates_are_compatible(context, generic_substitution, input_count, required, provided)? {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Writes a trait member's condition for the implementation member, where `Self` is the implementation's.
pub(super) fn substitute_requirement_term(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    own_self: bray_symbols::TypeId,
    condition: bray_symbols::ConstantTermId,
) -> Result<bray_symbols::ConstantTermId, FactQueryError> {
    let values = context.values;
    let application = values.trait_application_data(context.trait_application);
    let condition = values.substitute_constant_term(condition, application.substitution())?;

    let condition = match generic_substitution {
        Some(substitution) => values.substitute_constant_term(condition, substitution)?,
        None => condition,
    };

    Ok(values.substitute_contextual_self_in_constant_term(
        condition,
        bray_symbols::SelfTypeContext::Trait(application.definition()),
        own_self,
    )?)
}

fn trusted_predicates_are_compatible(
    context: &CompatibilityContext<'_, '_>,
    generic_substitution: Option<GenericSubstitutionId>,
    input_count: usize,
    requirement: bray_symbols::PredicateSemanticSummary,
    fulfillment: bray_symbols::PredicateSemanticSummary,
) -> Result<bool, FactQueryError> {
    let values = context.values;
    let subject = context.subject;
    let trait_application = context.trait_application;

    let (Some(required), Some(provided)) = (requirement.condition(), fulfillment.condition()) else {
        return Ok(false);
    };

    let application = values.trait_application_data(trait_application);
    let required = values.substitute_constant_term(required, application.substitution())?;

    let required = match generic_substitution {
        Some(substitution) => values.substitute_constant_term(required, substitution)?,
        None => required,
    };

    let required = values.substitute_contextual_self_in_constant_term(
        required,
        bray_symbols::SelfTypeContext::Trait(application.definition()),
        subject,
    )?;

    let required = bray_checker::execution_condition_from_type_term(values, required, input_count)?;

    let provided = bray_checker::execution_condition_from_type_term(values, provided, input_count)?;

    Ok(required != bray_checker::ExecutionCondition::unknown() && required == provided)
}

fn phase_behavior_mismatch(
    requirement: &CallablePhaseBehavior,
    fulfillment: &CallablePhaseBehavior,
) -> Option<CallableBehaviorComponent> {
    if fulfillment.trusted_capabilities().iter().any(|provided| {
        !requirement
            .trusted_capabilities()
            .iter()
            .any(|required| required.capability() == provided.capability())
    }) {
        return Some(CallableBehaviorComponent::TrustedCapabilities);
    }

    (requirement.execution_requirements() != fulfillment.execution_requirements())
        .then_some(CallableBehaviorComponent::ExecutionRequirements)
}
