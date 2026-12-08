use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundReferenceTarget, StorageAccessPlan, StorageAccessPurpose, StorageAccessRoot, StorageIdentity,
    StorageIdentityId, StoragePlan,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticOwnedInputChange, SeverityKind,
};

use super::flow::{ExecutionFlow, ExecutionFlowDomain};
use super::state::ExecutionState;
use crate::{CheckerQueryResult, CheckerRequestContext, ExecutionCondition, ExecutionPlace};

/// Reports each postcondition mention of an owned input that the body changes or moves on a
/// path to normal completion. Callers substitute their argument for the input, so such a
/// postcondition would describe a value that no longer exists. Returns whether it reported one.
pub(super) fn report_changed_owned_inputs<C: CheckerRequestContext + ?Sized>(
    flow: &ExecutionFlow<'_, '_, C>,
    references: &[crate::PostconditionInputReference],
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<bool, C::UpstreamError> {
    let inputs = references
        .iter()
        .map(|reference| reference.input)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|input| owned_input_identity(&flow.domain, input).map(|identity| (input, identity)))
        .collect::<Vec<_>>();

    let changes = completion_changes(flow, &inputs);

    for reference in references {
        let Some(change) = changes.get(&reference.input) else {
            continue;
        };

        diagnostics.add(
            Diagnostic::new(
                crate::diagnostic::diagnostic_id(diagnostics.len()),
                DiagnosticKind::CheckingPostconditionChangedOwnedInput,
                SeverityKind::Error,
            )
            .with_primary_span(reference.source)
            .with_arg(DiagnosticArg::referenced_name(super::diagnostic::input_name(
                &flow.domain,
                reference.input,
            )?))
            .with_arg(DiagnosticArg::owned_input_change(*change))
            .with_label(DiagnosticLabel::primary(
                DiagnosticLabelKind::ChangedOwnedInput,
                reference.source,
            )),
        );
    }

    Ok(!changes.is_empty())
}

/// The storage of a by-value parameter or consumed receiver. Borrowed inputs keep their caller's storage.
fn owned_input_identity<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    input: BoundReferenceTarget,
) -> Option<StorageIdentityId> {
    let place = ExecutionPlace::from(input);

    let (identity, _) = domain
        .storage
        .identity_entries()
        .filter(|(_, identity)| {
            matches!(
                identity,
                StorageIdentity::Parameter(_) | StorageIdentity::Receiver(_) | StorageIdentity::AnonymousParameter(_)
            )
        })
        .find(|(identity, _)| ExecutionPlace::storage_identity(domain.storage, *identity).as_ref() == Some(&place))?;

    let ty = domain.storage.storage_type(identity)?;

    (!matches!(
        domain.request.semantic_values().type_data(ty),
        bray_symbols::TypeData::Borrow { .. }
    ))
    .then_some(identity)
}

/// How one access changes an owned input's storage. An access that follows a reference or address
/// the input holds reaches other storage and does not count.
fn input_change(
    storage: &StoragePlan,
    plan: StorageAccessPlan,
    identity: StorageIdentityId,
) -> Option<DiagnosticOwnedInputChange> {
    let access = storage
        .access(plan.access())
        .expect("a planned access retains its storage access");

    let indirect = storage
        .reference_route(plan.access())
        .is_some_and(|(_, route)| route.reads().any(|(_, index, _, _)| index < access.projections().len()));

    if access.root() != StorageAccessRoot::Storage(identity) || indirect {
        return None;
    }

    match storage.effective_purpose(plan) {
        StorageAccessPurpose::Move => Some(DiagnosticOwnedInputChange::Moved),
        StorageAccessPurpose::Assignment
        | StorageAccessPurpose::Initialize
        | StorageAccessPurpose::Write
        | StorageAccessPurpose::Borrow(bray_symbols::BorrowKind::Mutable) => Some(DiagnosticOwnedInputChange::Changed),
        _ => None,
    }
}

/// How the body changes each owned input on a path that reaches a normal completion.
/// End-of-body cleanup performs no body access, so it does not count.
fn completion_changes<C: CheckerRequestContext + ?Sized>(
    flow: &ExecutionFlow<'_, '_, C>,
    inputs: &[(BoundReferenceTarget, StorageIdentityId)],
) -> BTreeMap<BoundReferenceTarget, DiagnosticOwnedInputChange> {
    let graph = flow.domain.graph;
    let storage = flow.domain.storage;

    // Most bodies never change an owned input that a postcondition reads, so skip the path search.
    let changes_any = !inputs.is_empty()
        && storage.access_plans().iter().any(|plan| {
            inputs
                .iter()
                .any(|(_, identity)| input_change(storage, *plan, *identity).is_some())
        });

    if !changes_any {
        return BTreeMap::new();
    }

    let mut completing = graph.completion_exits().map(|exit| exit.block()).collect::<BTreeSet<_>>();
    let mut pending = completing.iter().copied().collect::<Vec<_>>();

    while let Some(block) = pending.pop() {
        for edge in graph.block(block).expect("a reached block belongs to its graph").predecessors() {
            let source = graph.edge(*edge).expect("a block edge belongs to its graph").source();

            if completing.insert(source) {
                pending.push(source);
            }
        }
    }

    let plans = completing
        .into_iter()
        .filter(|block| flow.output_states(*block).next().is_some())
        .flat_map(|block| graph.block(block).expect("a reached block belongs to its graph").operations())
        .flat_map(|operation| {
            graph
                .operation(*operation)
                .expect("a block operation belongs to its graph")
                .kind()
                .storage_plans(storage)
        });

    let mut changes = BTreeMap::<_, DiagnosticOwnedInputChange>::new();

    for plan in plans {
        for (input, identity) in inputs {
            if let Some(change) = input_change(storage, plan, *identity) {
                let current = changes.entry(*input).or_insert(change);

                *current = (*current).max(change);
            }
        }
    }

    changes
}

pub(super) fn unproven_postcondition<C: CheckerRequestContext + ?Sized>(
    flow: &ExecutionFlow<'_, '_, C>,
    postconditions: &[(ExecutionCondition, bray_source::SourceSpan)],
) -> Option<(bray_source::SourceSpan, crate::UnprovenExecutionCondition)> {
    if postconditions.is_empty() {
        return None;
    }

    let mut failed = vec![None; postconditions.len()];

    for exit in flow.domain.graph.completion_exits() {
        for state in flow.output_states(exit.block()) {
            check_postconditions(&flow.domain, state, postconditions, &mut failed);
        }
    }

    postconditions
        .iter()
        .zip(failed)
        .find_map(|((_, span), failed)| failed.map(|failed| (*span, failed)))
}

pub(in crate::analysis::guarantee) fn check_postconditions<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    postconditions: &[(ExecutionCondition, bray_source::SourceSpan)],
    failed: &mut [Option<crate::UnprovenExecutionCondition>],
) {
    let proof = state.proof();

    for ((required, _), failed) in postconditions.iter().zip(failed) {
        if failed.is_some() {
            continue;
        }

        let condition = domain.completion_condition(state, required, &domain.returned_value(state));

        if !proof.satisfies(&condition) {
            let result = domain.returned_value(state);

            *failed = Some(crate::UnprovenExecutionCondition::new(required.clone(), &condition, [&result]));
        }
    }
}
