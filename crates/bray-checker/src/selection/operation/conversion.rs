use std::borrow::Cow;

use bray_bound_tree::{BoundExpression, ConversionTarget, SelectedConversion, SelectedOperation};
use bray_compiler_known::{RepresentationRole, ScalarShape};
use bray_symbols::{
    AccessClauses, AccessPath, AccessPathRoot, CallableConstness, CallableExecutionPromise, CallableTypeData,
    CheckedConstraintKind, ExecutionProperty, GenericArgument, PredicateSemanticSummary, ProofOutcome, SymbolOrdinal,
    TypeData, TypeId,
};

use crate::execution_guarantees::ExecutionCondition;
use crate::{CheckerQueryError, CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

pub(in crate::selection) fn implicit_input_conversion<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expression: bray_bound_tree::BoundExpressionId,
    source: TypeId,
    target: TypeId,
) -> Option<SelectedConversion> {
    let values = request.semantic_values();

    let is_lambda = matches!(
        request.view().expression(expression),
        Some(BoundExpression::AnonymousCallable(_))
    );

    // A lambda takes the type of its place. Its own contract is compared with that type once all types are known.
    let has_type = |ty| source == ty || is_lambda && callable_shapes_match(values, source, ty);

    let kind = if has_type(target) || crate::type_check::empty_braces_accept_type(request, expression, target) {
        ConversionTarget::Identity
    } else if matches!(values.type_data(target), TypeData::Nullable(contained) if has_type(*contained)) {
        ConversionTarget::NullablePresent
    } else if crate::type_check::numeric_literal_accepts_type(request, expression, target) {
        ConversionTarget::BuiltInScalar
    } else {
        return None;
    };

    Some(SelectedConversion::new(source, target, kind))
}

/// Resolves the complete compiler-defined conversion plan when one applies.
pub fn built_in_conversion_plan<C>(
    request: CheckerUnitView<'_, C>,
    source: TypeId,
    target: TypeId,
) -> CheckerQueryResult<Option<SelectedConversion>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    built_in_conversion_plan_for_context(request.context(), source, target)
}

/// Resolves a compiler-defined conversion without requiring a bound unit.
pub fn built_in_conversion_plan_for_context<C>(
    request: &C,
    source: TypeId,
    target: TypeId,
) -> CheckerQueryResult<Option<SelectedConversion>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let selected = |kind| Ok(Some(SelectedConversion::new(source, target, kind)));

    if source == target {
        return selected(ConversionTarget::Identity);
    }

    if callable_contract_conversion_is_valid(request, source, target)? {
        return selected(ConversionTarget::CallableContract);
    }

    if scalar_conversion_is_valid(request, source, target) {
        return selected(ConversionTarget::BuiltInScalar);
    }

    let Some(children) = composite_conversion_children_for_context(request, source, target) else {
        return Ok(None);
    };

    let mut plans = Vec::with_capacity(children.len());

    for (source, target) in children {
        let Some(plan) = built_in_conversion_plan_for_context(request, source, target)? else {
            return Ok(None);
        };

        plans.push(plan);
    }

    selected(ConversionTarget::Composite(plans.into()))
}

pub(super) fn validate_conversion<C>(
    request: CheckerUnitView<'_, C>,
    conversion: &SelectedConversion,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut pending = vec![conversion];

    while let Some(conversion) = pending.pop() {
        let source = conversion.source_type();
        let target = conversion.target_type();

        let is_valid = match conversion.target() {
            ConversionTarget::Identity => source == target,
            ConversionTarget::CallableContract => {
                callable_contract_conversion_is_valid(request.context(), source, target)?
            }
            ConversionTarget::NullablePresent => {
                let target = request.semantic_values().type_data(target);

                matches!(target, TypeData::Nullable(contained) if *contained == source)
            }
            ConversionTarget::BuiltInScalar => scalar_conversion_is_valid(request.context(), source, target),
            ConversionTarget::CVariadicPromotion => c_variadic_promotion_target(request, source) == Some(target),
            ConversionTarget::Composite(children) => {
                let is_valid = composite_conversion_shape_is_valid(request, source, target, children);

                if is_valid {
                    pending.extend(children.iter());
                }

                is_valid
            }
            ConversionTarget::Trait { requirement, .. } => {
                source != target
                    && requirement.subject() == source
                    && trait_application_targets(request, requirement.trait_application(), target)
            }
            ConversionTarget::TraitConstraint { .. } => source != target,
        };

        if !is_valid {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Checks whether a callable conversion preserves the signature and cannot invent a promise.
/// The supplied callable's implementation must independently pass execution certification.
pub fn callable_contract_conversion_is_valid<C>(
    request: &C,
    source: TypeId,
    target: TypeId,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();
    let source = values.type_data(source);
    let target = values.type_data(target);

    let (TypeData::Callable(source), TypeData::Callable(target)) = (source, target) else {
        return Ok(false);
    };

    // Each group of the target with static guards is a contract of its own, for the generic arguments that meet them.
    let mut groups = vec![&[][..]];

    for promise in target.phase_behaviors().body().execution_promises() {
        let mut can_hold = !groups.contains(&promise.conditions());

        for condition in promise.conditions() {
            can_hold = can_hold && request.static_condition_outcome(*condition, &[])? != ProofOutcome::Disproven;
        }

        if can_hold {
            groups.push(promise.conditions());
        }
    }

    for given in groups {
        let source = with_held_conditions(request, source, given)?;
        let target = with_held_conditions(request, target, given)?;

        if !settled_contract_is_compatible(request, &source, &target)? {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Returns a callable type whose promises hold for every call where some `given` conditions do.
fn with_held_conditions<'callable, C>(
    request: &C,
    callable: &'callable CallableTypeData,
    given: &[CheckedConstraintKind],
) -> CheckerQueryResult<Cow<'callable, CallableTypeData>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let phases = callable.phase_behaviors();

    if phases
        .body()
        .execution_promises()
        .iter()
        .all(|promise| promise.conditions().is_empty())
    {
        return Ok(Cow::Borrowed(callable));
    }

    let phases = phases.clone().with_held_conditions(|condition| {
        Ok::<_, CheckerQueryError<C::UpstreamError>>(
            request.static_condition_outcome(condition, given)? == ProofOutcome::Proven,
        )
    })?;

    Ok(Cow::Owned(callable.clone().with_phase_behaviors(phases)))
}

/// Compares two callable types by the promises that depend on no static condition.
fn settled_contract_is_compatible<C>(
    request: &C,
    source: &CallableTypeData,
    target: &CallableTypeData,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let values = request.semantic_values();
    let phases = source.phase_behaviors();
    let target_phases = target.phase_behaviors();

    let has_compatible_contracts = has_same_shape(source, target)
        && phase_contract_is_compatible(
            values,
            source.parameters().len(),
            phases.invocation(),
            target_phases.invocation(),
        )
        && phases.deferred_execution().zip(target_phases.deferred_execution()).is_none_or(
            |(source_phase, target_phase)| {
                phase_contract_is_compatible(values, source.parameters().len(), source_phase, target_phase)
            },
        );

    Ok(has_compatible_contracts && access_clauses_are_compatible(request, source, target)?)
}

/// Whether two types are callable types that differ in nothing but their contracts.
pub(crate) fn callable_shapes_match(values: &bray_symbols::SemanticValueStore, source: TypeId, target: TypeId) -> bool {
    matches!(
        (values.type_data(source), values.type_data(target)),
        (TypeData::Callable(source), TypeData::Callable(target)) if has_same_shape(source, target)
    )
}

fn has_same_shape(source: &CallableTypeData, target: &CallableTypeData) -> bool {
    source.parameters().len() == target.parameters().len()
        // Owned binding mutation is local to each implementation. Borrow
        // authority remains part of the parameter type and must still match.
        && source
            .parameters()
            .iter()
            .zip(target.parameters())
            .all(|(source, target)| {
                source.name() == target.name()
                    && source.position() == target.position()
                    && source.ty() == target.ty()
            })
        && source.is_variadic() == target.is_variadic()
        && source.result() == target.result()
        && source.constness() == target.constness()
        && source.trust() == target.trust()
        && source.abi() == target.abi()
        && phases_have_same_structure(
            source.phase_behaviors().invocation(),
            target.phase_behaviors().invocation(),
        )
        && match (
            source.phase_behaviors().deferred_execution(),
            target.phase_behaviors().deferred_execution(),
        ) {
            (Some(source), Some(target)) => phases_have_same_structure(source, target),
            (None, None) => true,
            _ => false,
        }
}

/// Checks that what the source's result can depend on and what a call of it can change stay within the target's clauses,
/// for every call and where the entry predicates of each of the target's promises hold.
fn access_clauses_are_compatible<C>(
    request: &C,
    source: &CallableTypeData,
    target: &CallableTypeData,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let names_static = source
        .phase_behaviors()
        .body()
        .clauses()
        .borrows()
        .is_some_and(|entries| entries.iter().any(is_static_entry));

    let body = target.phase_behaviors().body();
    let met = body.clauses().required();

    // Callers of the target only meet what the target requires.
    if !source
        .phase_behaviors()
        .body()
        .clauses()
        .required()
        .iter()
        .all(|required| met.contains(required))
    {
        return Ok(false);
    }

    let limits = body.settled_promises().map(|promise| (promise.entry(), promise.clauses()));

    for (entry, limit) in std::iter::once((&[][..], body.clauses())).chain(limits) {
        // Without clauses, only a static that the source names has to be named.
        let limits_source = !limit.is_empty() || entry.is_empty() && names_static;

        if limits_source && !access_clauses_stay_within(request, source, target, entry, limit)? {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Checks that what the source's result can depend on and what a call of it can change stay within the clauses `limit`
/// where the entry predicates `entry` and the target's requirements hold. A limit without a clause allows everything but
/// a result that leads to a static that can change.
fn access_clauses_stay_within<C>(
    request: &C,
    source: &CallableTypeData,
    target: &CallableTypeData,
    entry: &[PredicateSemanticSummary],
    limit: &AccessClauses,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let body = source.phase_behaviors().body();

    let promises = applicable_promises(
        request.semantic_values(),
        source.parameters().len(),
        body,
        target.phase_behaviors().body(),
        entry,
    );

    let is_pure = body.promises(ExecutionProperty::Pure)
        || promises.iter().any(|promise| promise.promises(ExecutionProperty::Pure));

    let source_clauses = promises.iter().fold(body.clauses().clone(), |clauses, promise| {
        clauses.narrowed_by(promise.clauses())
    });

    let within = |entries: &[AccessPath], limit: &[AccessPath]| {
        entries.iter().all(|entry| limit.iter().any(|allowed| allowed.covers(entry)))
    };

    // A result can lead to a static without naming it when nothing can change the static through it.
    for entry in source_clauses.borrows().unwrap_or_default() {
        let is_named = limit.borrows().is_some_and(|limit| within(std::slice::from_ref(entry), limit));

        if is_static_entry(entry) && !is_named && request.names_changeable_static(entry)? {
            return Ok(false);
        }
    }

    if let Some(limit) = limit.borrows() {
        let is_within = match source_clauses.borrows() {
            Some(entries) => entries
                .iter()
                .all(|entry| is_static_entry(entry) || within(std::slice::from_ref(entry), limit)),
            None => !request.may_contain_borrow(source.result())? || within(&borrowing_inputs(request, source)?, limit),
        };

        if !is_within {
            return Ok(false);
        }
    }

    if let Some(limit) = limit.writes() {
        let is_within = match source_clauses.writes() {
            Some(entries) => within(entries, limit),
            None if is_pure => true,
            None => {
                // A `const` callable changes only what its inputs reach.
                let stays_inside = source.constness() == CallableConstness::Constant
                    || limit.iter().any(|allowed| *allowed.root() == AccessPathRoot::External);

                stays_inside && within(&borrowing_inputs(request, source)?, limit)
            }
        };

        if !is_within {
            return Ok(false);
        }
    }

    Ok(limit
        .isolated()
        .iter()
        .all(|isolation| source_clauses.isolated().contains(isolation)))
}

/// Whether an entry of a clause names a static or a part of one.
const fn is_static_entry(entry: &AccessPath) -> bool {
    matches!(entry.root(), AccessPathRoot::Static(..))
}

/// Returns an entry for each whole input of a callable type that can contain a borrow. A result can depend on no other
/// input, and a call can change nothing through one.
fn borrowing_inputs<C>(
    request: &C,
    callable: &CallableTypeData,
) -> CheckerQueryResult<Vec<AccessPath>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut inputs = Vec::new();

    for (parameter, position) in callable.parameters().iter().zip(0..) {
        if !request.may_contain_borrow(parameter.ty())? {
            continue;
        }

        let input = AccessPath::new(AccessPathRoot::Parameter(SymbolOrdinal::new(position)), []);

        inputs.push(match request.semantic_values().type_data(parameter.ty()) {
            TypeData::Borrow { kind, .. } => input.borrowed(*kind),
            _ => input,
        });
    }

    Ok(inputs)
}

/// Whether two phases of callable types differ in nothing but what their contracts state.
fn phases_have_same_structure(
    source: &bray_symbols::CallablePhaseBehavior,
    target: &bray_symbols::CallablePhaseBehavior,
) -> bool {
    let without_contract = |phase: &bray_symbols::CallablePhaseBehavior| {
        phase
            .clone()
            .with_may_unwind(true)
            .with_execution_properties([])
            .with_execution_promises([])
            .with_predicates([], [])
            .with_trusted_capabilities([])
            .with_clauses(AccessClauses::default())
    };

    without_contract(source) == without_contract(target)
}

/// Compares what a caller meets and gets in one phase. Trusted capabilities are authority of the body, which no caller
/// sees. The access clauses are compared separately, because the promises of the source can narrow them.
fn phase_contract_is_compatible(
    values: &bray_symbols::SemanticValueStore,
    parameter_count: usize,
    source: &bray_symbols::CallablePhaseBehavior,
    target: &bray_symbols::CallablePhaseBehavior,
) -> bool {
    (target.may_unwind() || !source.may_unwind())
        && phase_guarantees_are_compatible(values, parameter_count, source, target)
}

/// Returns the condition that a predicate of a callable type states about the inputs of a call.
fn stated_condition(
    values: &bray_symbols::SemanticValueStore,
    parameter_count: usize,
    predicate: &PredicateSemanticSummary,
) -> ExecutionCondition {
    predicate
        .condition()
        .map(|term| {
            crate::execution_guarantees::execution_condition_from_type_term(values, term, parameter_count)
                .expect("published callable predicates retain valid semantic identities")
        })
        .unwrap_or_else(ExecutionCondition::unknown)
}

/// Returns the promises of the source that hold for every call that meets the target's requirements and `entry`.
fn applicable_promises<'source>(
    values: &bray_symbols::SemanticValueStore,
    parameter_count: usize,
    source: &'source bray_symbols::CallablePhaseBehavior,
    target: &bray_symbols::CallablePhaseBehavior,
    entry: &[PredicateSemanticSummary],
) -> Vec<&'source CallableExecutionPromise> {
    let mut known = std::collections::BTreeSet::new();

    for predicate in target.predicate_requirements().iter().chain(entry) {
        stated_condition(values, parameter_count, predicate).assume(true, &mut known);
    }

    source
        .settled_promises()
        .filter(|promise| {
            promise
                .entry()
                .iter()
                .all(|predicate| stated_condition(values, parameter_count, predicate).prove(&known) == Some(true))
        })
        .collect()
}

fn phase_guarantees_are_compatible(
    values: &bray_symbols::SemanticValueStore,
    parameter_count: usize,
    source: &bray_symbols::CallablePhaseBehavior,
    target: &bray_symbols::CallablePhaseBehavior,
) -> bool {
    let decode = |predicate: &PredicateSemanticSummary| stated_condition(values, parameter_count, predicate);

    let requirements =
        source.predicate_requirements().iter().all(|condition| {
            // Whether a contract asserts a condition doesn't change the condition.
            if target.predicate_requirements().iter().any(|candidate| {
                candidate.condition() == condition.condition() && candidate.domain() == condition.domain()
            }) {
                return true;
            }

            let mut known = std::collections::BTreeSet::new();

            for candidate in target
                .predicate_requirements()
                .iter()
                .filter(|candidate| candidate.domain() == condition.domain())
            {
                decode(candidate).assume(true, &mut known);
            }

            decode(condition).prove(&known) == Some(true)
        });

    let promised = |entry: &[PredicateSemanticSummary], property| {
        source.promises(property)
            || applicable_promises(values, parameter_count, source, target, entry)
                .iter()
                .any(|promise| promise.promises(property))
    };

    let entry_facts = std::collections::BTreeSet::new();

    let completion = |predicate| {
        // Conversion has no captured invocation inputs. Exit facts must not prove an
        // entry guard, even when both snapshots name the same formal parameter.
        decode(predicate).capture_entry(&|_| ExecutionCondition::unknown(), &entry_facts, &entry_facts)
    };

    let postconditions =
        target.predicate_guarantees().iter().all(|condition| {
            if source.predicate_guarantees().iter().any(|candidate| {
                candidate.condition() == condition.condition() && candidate.domain() == condition.domain()
            }) {
                return true;
            }

            let mut known = std::collections::BTreeSet::new();

            for candidate in source
                .predicate_guarantees()
                .iter()
                .filter(|candidate| candidate.domain() == condition.domain())
            {
                completion(candidate).assume(true, &mut known);
            }

            completion(condition).prove(&known) == Some(true)
        });

    requirements
        && postconditions
        && target.execution_properties().iter().all(|property| promised(&[], *property))
        && target
            .settled_promises()
            .all(|promise| promise.properties().iter().all(|property| promised(promise.entry(), *property)))
}

fn scalar_conversion_is_valid<C>(request: &C, source: TypeId, target: TypeId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(source) = crate::representation::type_representation_for_context(request, source) else {
        return false;
    };

    let Some(target) = crate::representation::type_representation_for_context(request, target) else {
        return false;
    };

    let target_width = request.selected_target().machine().pointer_width_bits().get();

    ScalarShape::for_role(source, target_width).is_some_and(|source| {
        ScalarShape::for_role(target, target_width).is_some_and(|target| source.converts_losslessly_to(target))
    })
}

pub(crate) fn c_variadic_promotion_target<C>(request: CheckerUnitView<'_, C>, source: TypeId) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let target = match crate::representation::type_representation(request, source) {
        Some(
            RepresentationRole::ScalarBool
            | RepresentationRole::ScalarI8
            | RepresentationRole::ScalarI16
            | RepresentationRole::ScalarU8
            | RepresentationRole::ScalarU16,
        ) => RepresentationRole::ScalarI32,
        Some(RepresentationRole::ScalarR32) => RepresentationRole::ScalarR64,
        _ => return None,
    };

    Some(crate::representation::representation_type(request, target))
}

fn composite_conversion_shape_is_valid<C>(
    request: CheckerUnitView<'_, C>,
    source: TypeId,
    target: TypeId,
    children: &[SelectedConversion],
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(expected) = composite_conversion_children_for_context(request.context(), source, target) else {
        return false;
    };

    if expected.len() != children.len() {
        return false;
    }

    for ((source, target), child) in expected.into_iter().zip(children) {
        if child.source_type() != source || child.target_type() != target {
            return false;
        }
    }

    true
}

/// Returns the ordered child conversion pairs for a compiler-defined composite conversion.
pub fn composite_conversion_children<C>(
    request: CheckerUnitView<'_, C>,
    source: TypeId,
    target: TypeId,
) -> Option<Vec<(TypeId, TypeId)>>
where
    C: CheckerRequestContext + ?Sized,
{
    composite_conversion_children_for_context(request.context(), source, target)
}

fn composite_conversion_children_for_context<C>(
    request: &C,
    source: TypeId,
    target: TypeId,
) -> Option<Vec<(TypeId, TypeId)>>
where
    C: CheckerRequestContext + ?Sized,
{
    let source_data = request.semantic_values().type_data(source);

    let target_data = request.semantic_values().type_data(target);

    let expected = match (source_data, target_data) {
        (TypeData::Tuple(source), TypeData::Tuple(target)) if source.len() == target.len() => {
            source.iter().copied().zip(target.iter().copied()).collect::<Vec<_>>()
        }
        (
            TypeData::Array { element: source_element, length: source_length },
            TypeData::Array { element: target_element, length: target_length },
        ) if source_length == target_length => vec![(*source_element, *target_element)],
        (TypeData::Nullable(source), TypeData::Nullable(target)) => vec![(*source, *target)],
        (TypeData::Tuple(elements), _) if elements.len() == 2 => {
            let component = complex_component_type(request, target)?;

            elements.iter().copied().map(|element| (element, component)).collect()
        }
        _ => return None,
    };

    Some(expected)
}

fn complex_component_type<C>(request: &C, target: TypeId) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let target_role = crate::representation::type_representation_for_context(request, target)?;

    let component = match target_role {
        RepresentationRole::ScalarC32 => RepresentationRole::ScalarR16,
        RepresentationRole::ScalarC64 => RepresentationRole::ScalarR32,
        RepresentationRole::ScalarC128 => RepresentationRole::ScalarR64,
        RepresentationRole::ScalarC256 => RepresentationRole::ScalarR128,
        _ => return None,
    };

    Some(crate::representation::representation_type_for_context(request, component))
}

fn trait_application_targets<C>(
    request: CheckerUnitView<'_, C>,
    application: bray_symbols::TraitApplicationId,
    target: TypeId,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let application = request.semantic_values().trait_application_data(application);

    let substitution = request.semantic_values().generic_substitution_data(application.substitution());

    matches!(
        substitution.bindings(),
        [binding] if binding.argument() == GenericArgument::Type(target)
    )
}

pub(super) const fn is_builtin_conversion(operation: &SelectedOperation) -> bool {
    let SelectedOperation::Conversion(conversion) = operation else {
        return false;
    };

    matches!(
        conversion.target(),
        ConversionTarget::Identity
            | ConversionTarget::CallableContract
            | ConversionTarget::NullablePresent
            | ConversionTarget::BuiltInScalar
            | ConversionTarget::CVariadicPromotion
            | ConversionTarget::Composite(_)
    )
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{BoundUnitId, ConversionTarget, SelectedConversion};
    use bray_compiler_known::{RepresentationRole, ScalarShape};

    use crate::CheckerUnitView;
    use crate::test_support::{
        TestCheckerContext, callable_entry, expression_unit, integer_literal_expression, push_expression, tuple_type,
    };

    use super::{c_variadic_promotion_target, validate_conversion};

    #[test]
    fn callable_contracts_preserve_all_three_predicate_domains() {
        use bray_symbols::{CallablePhaseBehavior, PredicateDomain, PredicateSemanticSummary};

        let values = crate::test_support::semantic_values();

        let result = values
            .intern_constant_term(bray_symbols::ConstantTermData::CallableArgument(
                bray_symbols::SymbolOrdinal::new(0),
            ))
            .expect("fixture completion result term must be valid");

        for condition in [None, Some(result)] {
            for source in [
                PredicateDomain::Value,
                PredicateDomain::Trusted,
                PredicateDomain::Execution,
            ] {
                for target in [
                    PredicateDomain::Value,
                    PredicateDomain::Trusted,
                    PredicateDomain::Execution,
                ] {
                    for guarantee in [false, true] {
                        let phase = |domain| {
                            let condition = PredicateSemanticSummary::new().with_condition(condition, domain);

                            let (requirements, guarantees) = if guarantee {
                                (Vec::new(), vec![condition])
                            } else {
                                (vec![condition], Vec::new())
                            };

                            CallablePhaseBehavior::empty().with_predicates(requirements, guarantees)
                        };

                        assert_eq!(
                            super::phase_contract_is_compatible(values, 0, &phase(source), &phase(target)),
                            source == target
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn c_variadic_arguments_use_the_default_scalar_promotions() {
        let placeholder = tuple_type([]);
        let unit = test_unit(BoundUnitId::new(87), placeholder);
        let context = TestCheckerContext::new(false);
        let entry = callable_entry(unit.key());

        let request = CheckerUnitView::new(&unit, &entry, &context);

        for (source, target) in [
            (RepresentationRole::ScalarBool, RepresentationRole::ScalarI32),
            (RepresentationRole::ScalarI8, RepresentationRole::ScalarI32),
            (RepresentationRole::ScalarI16, RepresentationRole::ScalarI32),
            (RepresentationRole::ScalarU8, RepresentationRole::ScalarI32),
            (RepresentationRole::ScalarU16, RepresentationRole::ScalarI32),
            (RepresentationRole::ScalarR32, RepresentationRole::ScalarR64),
        ] {
            let source = crate::representation::representation_type(request, source);

            let target = crate::representation::representation_type(request, target);

            assert_eq!(c_variadic_promotion_target(request, source), Some(target));
        }

        for role in [
            RepresentationRole::ScalarI32,
            RepresentationRole::ScalarU32,
            RepresentationRole::ScalarR64,
        ] {
            let ty = crate::representation::representation_type(request, role);

            assert_eq!(c_variadic_promotion_target(request, ty), None);
        }
    }

    #[test]
    fn target_sized_integers_convert_to_their_fixed_128_bit_domains() {
        let Some(signed) = ScalarShape::for_role(RepresentationRole::ScalarIsize, 128) else {
            panic!("target-sized signed integers must have a scalar shape");
        };

        let Some(unsigned) = ScalarShape::for_role(RepresentationRole::ScalarUsize, 128) else {
            panic!("target-sized unsigned integers must have a scalar shape");
        };

        assert!(signed.converts_losslessly_to(ScalarShape::Signed(128)));
        assert!(unsigned.converts_losslessly_to(ScalarShape::Unsigned(128)));
        assert!(!signed.converts_losslessly_to(ScalarShape::Signed(64)));
        assert!(!unsigned.converts_losslessly_to(ScalarShape::Unsigned(64)));
    }

    #[test]
    fn composite_conversions_validate_and_retain_nested_conversion_plans() {
        let element = tuple_type([]);
        let source = tuple_type([element]);
        let target = tuple_type([element]);

        let child = SelectedConversion::new(element, element, ConversionTarget::Identity);

        let conversion = SelectedConversion::new(source, target, ConversionTarget::Composite([child.clone()].into()));

        let unit = test_unit(BoundUnitId::new(85), source);
        let context = TestCheckerContext::new(false);

        assert!(validate(&unit, &context, &conversion));

        assert_eq!(conversion.target(), &ConversionTarget::Composite([child].into()));
    }

    #[test]
    fn composite_conversions_reject_incomplete_nested_plans() {
        let element = tuple_type([]);
        let source = tuple_type([element]);
        let target = tuple_type([element]);

        let conversion = SelectedConversion::new(source, target, ConversionTarget::Composite([].into()));

        let unit = test_unit(BoundUnitId::new(86), source);
        let context = TestCheckerContext::new(false);

        assert!(!validate(&unit, &context, &conversion));
    }

    fn test_unit(unit: BoundUnitId, ty: bray_symbols::TypeId) -> bray_bound_tree::BoundUnit {
        expression_unit(unit, |tree, origin| {
            let expression = push_expression(tree, integer_literal_expression(origin, Some(ty)));

            vec![expression]
        })
        .0
    }

    fn validate(
        unit: &bray_bound_tree::BoundUnit,
        context: &TestCheckerContext,
        conversion: &SelectedConversion,
    ) -> bool {
        let entry = callable_entry(unit.key());

        let request = CheckerUnitView::new(unit, &entry, context);

        validate_conversion(request, conversion).expect("the test context answers every query")
    }
}
