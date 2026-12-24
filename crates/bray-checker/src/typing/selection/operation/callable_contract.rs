use std::borrow::Cow;

use bray_symbols::{
    AccessClauses, AccessPath, AccessPathRoot, CallableConstness, CallableExecutionPromise, CallableTypeData,
    CheckedConstraintKind, ExecutionProperty, PredicateSemanticSummary, ProofOutcome, SymbolOrdinal, TypeData, TypeId,
};

use crate::execution_guarantees::{ExecutionCondition, hidden_end};
use crate::{CheckerQueryError, CheckerQueryResult, CheckerRequestContext};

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

    if !has_compatible_contracts || hides_end(request, source, target) {
        return Ok(false);
    }

    access_clauses_are_compatible(request, source, target)
}

/// Whether a conversion of a callable is wrong because callers through the target couldn't know that the source ends a
/// trusted condition which the target requires.
pub fn conversion_hides_end<C: CheckerRequestContext + ?Sized>(request: &C, source: TypeId, target: TypeId) -> bool {
    let values = request.semantic_values();

    matches!(
        (values.type_data(source), values.type_data(target)),
        (TypeData::Callable(source), TypeData::Callable(target))
            if has_same_shape(source, target) && hides_end(request, source, target)
    )
}

/// Whether the source ends a trusted condition that the target requires and the target doesn't say so. Callers through the
/// target would still rely on the condition after the call.
fn hides_end<C: CheckerRequestContext + ?Sized>(
    request: &C,
    source: &CallableTypeData,
    target: &CallableTypeData,
) -> bool {
    let stated = |predicates: &[PredicateSemanticSummary]| {
        predicates
            .iter()
            .map(|predicate| stated_condition(request.semantic_values(), source.parameters().len(), predicate))
            .collect::<Vec<_>>()
    };

    let promised = stated(source.phase_behaviors().body().predicate_guarantees());

    !promised.is_empty()
        && hidden_end(
            request,
            &stated(target.phase_behaviors().invocation().predicate_requirements()),
            &promised,
            &stated(target.phase_behaviors().body().predicate_guarantees()),
        )
        .is_some()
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
    let leads_outside = source.phase_behaviors().body().clauses().outside_borrows().next().is_some();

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
        // Without clauses, only storage that no input leads to has to be named.
        let limits_source = !limit.is_empty() || entry.is_empty() && leads_outside;

        if limits_source && !access_clauses_stay_within(request, source, target, entry, limit)? {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Checks that what the source's result can depend on and what a call of it can change stay within the clauses `limit`
/// where the entry predicates `entry` and the target's requirements hold. A limit without a clause allows everything but
/// a result through which code can change storage that no input leads to.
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

    // A result can lead to storage that no input leads to without naming it when nothing can change it through the result.
    for entry in source_clauses.outside_borrows() {
        let is_named = limit.borrows().is_some_and(|limit| within(std::slice::from_ref(&entry), limit));

        if !is_named && request.changes_outside(&entry, source.result())? {
            return Ok(false);
        }
    }

    if let Some(limit) = limit.borrows() {
        let is_within = match source_clauses.borrows() {
            Some(entries) => entries
                .iter()
                .all(|entry| entry.is_outside() || within(std::slice::from_ref(entry), limit)),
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

#[cfg(test)]
mod tests {
    use bray_symbols::{CallablePhaseBehavior, PredicateDomain, PredicateSemanticSummary};

    #[test]
    fn callable_contracts_preserve_all_three_predicate_domains() {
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
}
