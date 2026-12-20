use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, SelectedArgument, SemanticSelection, SemanticSelectionEntry,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{CallableSignatureQuery, GenericConstraintsQuery, GenericTypeConstraintsQuery, TypeData};

use super::super::built_in_operator::{self};
use crate::type_check::{ExpressionTypeSession, SessionProgress};
use crate::{
    CallableCandidate, CallableSelectionRequest, CandidateSelection, CheckerOutcome, CheckerQueryError,
    CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView,
};

use super::constraints::CandidateRejection;
use super::expectation::add_candidate_expectations;
use super::materialize::{dependency_progress, materialize_call_candidates};
use super::prepare::{PreparedCall, PreparedExpressions};
use super::receiver::receiver_capability;

pub(in crate::expression) fn converge<C>(
    request: CheckerUnitView<'_, C>,
    prepared: &PreparedExpressions,
    session: &mut ExpressionTypeSession<'_, C>,
) -> Result<SessionProgress<()>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    loop {
        let revision = session.revision();

        if session.propagate().is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        built_in_operator::apply_evidence(request, prepared.built_in_operators(), session);

        let types = session.preview();

        built_in_operator::apply_operand_expectations(request, &types, prepared.built_in_operators(), session);

        if add_candidate_expectations(request, &types, prepared, session)?.is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        if session.revision() != revision {
            continue;
        }

        if apply_selected_call_evidence(request, &types, prepared, session)?.is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        if session.revision() == revision {
            return Ok(SessionProgress::Complete(()));
        }
    }
}

fn apply_selected_call_evidence<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedExpressions,
    session: &mut ExpressionTypeSession<'_, C>,
) -> Result<SessionProgress<()>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    for prepared_call in &prepared.calls {
        if request.is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        let materialized = match dependency_progress(materialize_call_candidates(
            request,
            types,
            prepared_call,
            &prepared.member_targets,
        ))? {
            SessionProgress::Complete(materialized) => materialized,
            SessionProgress::Cancelled => return Ok(SessionProgress::Cancelled),
        };

        let Some(materialized) = materialized else {
            continue;
        };

        let candidates = &materialized.candidates;

        let outcome = select_prepared_call(request, types, prepared_call, &prepared.member_targets, candidates);

        match outcome {
            CheckerOutcome::Complete(result) => {
                if let CandidateSelection::Selected(selection) = result.value() {
                    apply_selected_signature(request, prepared_call, candidates, selection, session)?;
                }
            }
            CheckerOutcome::Cancelled => return Ok(SessionProgress::Cancelled),
            CheckerOutcome::UpstreamFailure(error) => {
                return Err(CheckerQueryError::Upstream(error));
            }
        }
    }

    Ok(SessionProgress::Complete(()))
}

fn apply_selected_signature<C>(
    request: CheckerUnitView<'_, C>,
    prepared: &PreparedCall,
    candidates: &[CallableCandidate],
    selection: &bray_bound_tree::SelectedCall,
    session: &mut ExpressionTypeSession<'_, C>,
) -> Result<(), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Call(call)) = request.view().expression(prepared.expression) else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_selected_signature"
        );
    };

    let Some(candidate) = candidates
        .iter()
        .find(|candidate| candidate.resolution() == selection.resolution())
    else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_selected_signature"
        );
    };

    session.add_evidence(call.callee(), candidate.callable_type());

    let callable = request.semantic_values().type_data(candidate.callable_type());

    let TypeData::Callable(callable) = callable else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_selected_signature"
        );
    };

    for argument in selection.arguments() {
        let SelectedArgument::Explicit { expression, parameter, ordinal, .. } = argument else {
            continue;
        };

        let Some(selected) = callable.parameters().get(*ordinal as usize) else {
            if callable.is_variadic() && parameter.is_none() {
                continue;
            }

            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_selected_signature"
            );
        };

        if let Some(parameter) = parameter {
            let Some(signature) = candidate.declaration_signature() else {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_selected_signature"
                );
            };

            if signature
                .parameters()
                .get(*ordinal as usize)
                .is_none_or(|signature| signature.parameter() != *parameter)
            {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_selected_signature"
                );
            }
        }

        session.add_expectation(*expression, selected.ty());
    }

    session.add_evidence(prepared.expression, selection.resolution().result().ty());

    Ok(())
}

pub(in crate::expression) fn final_selections<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedExpressions,
) -> crate::CheckerQueryResult<Option<(Vec<SemanticSelectionEntry>, DiagnosticBag)>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let mut entries = Vec::new();
    let mut diagnostics = DiagnosticBag::new();

    for prepared_call in &prepared.calls {
        let materialized = match materialize_call_candidates(request, types, prepared_call, &prepared.member_targets) {
            Ok(materialized) => materialized,
            Err(CheckerQueryError::Cancelled) => return Ok(None),
            Err(CheckerQueryError::Upstream(error)) => {
                return Err(CheckerQueryError::Upstream(error));
            }
        };

        let Some(materialized) = materialized else {
            continue;
        };

        diagnostics.add_range(materialized.diagnostics);

        match select_prepared_call(
            request,
            types,
            prepared_call,
            &prepared.member_targets,
            &materialized.candidates,
        ) {
            CheckerOutcome::Complete(result) => {
                let (selection, selection_diagnostics) = result.into_parts();

                match materialized.rejection_hint {
                    Some(rejection) => {
                        for diagnostic in selection_diagnostics {
                            diagnostics.add(explained(request, diagnostic, rejection)?);
                        }
                    }
                    None => diagnostics.add_range(selection_diagnostics),
                }

                if let CandidateSelection::Selected(selection) = selection {
                    entries.push(SemanticSelectionEntry::new(
                        prepared_call.expression,
                        SemanticSelection::Call(selection),
                    ));
                }
            }
            CheckerOutcome::Cancelled => return Ok(None),
            CheckerOutcome::UpstreamFailure(error) => {
                return Err(CheckerQueryError::Upstream(error));
            }
        }
    }

    entries.extend(built_in_operator::selections(request, types, prepared.built_in_operators()));

    Ok(Some((entries, diagnostics)))
}

/// Explains a call that found no candidate because the constraints of a candidate were disproven. A type condition
/// that a type of the call doesn't satisfy becomes the error itself.
fn explained<C>(
    request: CheckerUnitView<'_, C>,
    diagnostic: Diagnostic,
    rejection: CandidateRejection,
) -> crate::CheckerQueryResult<Diagnostic, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    if diagnostic.kind() != DiagnosticKind::CheckingNoApplicableCandidate {
        return Ok(diagnostic);
    }

    Ok(match rejection {
        CandidateRejection::Hint(hint) => diagnostic.with_note(DiagnosticNote::new(hint)),
        CandidateRejection::Condition { condition, subject } => {
            let span = diagnostic.primary_span().expect("a call without candidates has a span");

            Diagnostic::new(
                diagnostic.id(),
                DiagnosticKind::CheckingTypeConditionNotSatisfied,
                SeverityKind::Error,
            )
            .with_arg(DiagnosticArg::actual_type(crate::diagnostic_type(request.context(), subject)?))
            .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition)))
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeCondition, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::CallNeedsTypeCondition))
        }
    })
}

fn select_prepared_call<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedCall,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    candidates: &[CallableCandidate],
) -> CheckerOutcome<CandidateSelection<bray_bound_tree::SelectedCall>, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let input = match call_selection_request(request, types, prepared, member_targets, []) {
        Ok(input) => input,
        Err(CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    };

    crate::selection::select_callable_candidates(request, types, &input, candidates)
}

pub(super) fn call_selection_request<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedCall,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    candidates: impl IntoIterator<Item = CallableCandidate>,
) -> CheckerQueryResult<CallableSelectionRequest, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let Some(BoundExpression::Call(call)) = request.view().expression(prepared.expression) else {
        panic!(
            "prepared callable selection {:?} must name a committed call",
            prepared.expression
        );
    };

    let member = member_targets.get(&call.callee()).cloned();

    let receiver = member.as_ref().filter(|member| member.is_callable_declaration()).and_then(|_| {
        match request.view().expression(call.callee()) {
            Some(BoundExpression::MemberAccess(member)) => Some(member.receiver()),
            Some(BoundExpression::TraitQualifiedMember(member)) => Some(member.receiver()),
            _ => None,
        }
    });

    let receiver = receiver
        .filter(|receiver| {
            !request.view().is_compile_time_qualifier(*receiver, None)
                && !member_targets
                    .get(receiver)
                    .is_some_and(bray_bound_tree::MemberTarget::is_type_qualifier)
        })
        .map(|receiver| {
            receiver_capability(request, types, member_targets, receiver)
                .map(|capability| crate::ReceiverSelection::new(receiver, capability))
        })
        .transpose()?;

    Ok(CallableSelectionRequest::new(
        prepared.expression,
        member,
        receiver,
        call.generic_arguments().iter().copied(),
        call.arguments().iter().cloned(),
        candidates,
    ))
}
