use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, SelectedArgument, SemanticSelection, SemanticSelectionEntry,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticType, SeverityKind,
};
use bray_symbols::{CallableSignatureQuery, GenericConstraintsQuery, GenericTypeConstraintsQuery, TypeData};

use super::super::built_in_operator::{self};
use super::super::generic_inference::InferenceFailure;
use super::super::pattern_reference::PreparedPatternReferences;
use crate::typing::inference::{ExpressionTypeSession, SessionProgress, has_reported_part};
use crate::typing::representation::is_unsized;
use crate::{
    CallableCandidate, CallableSelectionRequest, CandidateSelection, CheckerOutcome, CheckerQueryError,
    CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView,
};

use super::constraints::CandidateRejection;
use super::expectation::add_candidate_expectations;
use super::materialize::{dependency_progress, materialize_call_candidates};
use super::prepare::{PreparedCall, SelectedExpressions};
use super::receiver::{is_qualifier, receiver_capability};
use super::view::formed_views;

pub(in crate::typing::expression) fn converge<C>(
    request: CheckerUnitView<'_, C>,
    prepared: &SelectedExpressions<'_>,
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
    prepared: &SelectedExpressions<'_>,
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
            session.is_final(),
        ))? {
            SessionProgress::Complete(materialized) => materialized,
            SessionProgress::Cancelled => return Ok(SessionProgress::Cancelled),
        };

        let Some(materialized) = materialized else {
            continue;
        };

        let candidates = &materialized.candidates;

        let outcome = select_prepared_call(
            request,
            types,
            prepared_call,
            &prepared.member_targets,
            candidates,
            session.is_final(),
        );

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

pub(in crate::typing::expression) fn final_selections<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    type_diagnostics: &mut DiagnosticBag,
    references: &PreparedPatternReferences,
    prepared: &SelectedExpressions<'_>,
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
        let materialized =
            match materialize_call_candidates(request, types, prepared_call, &prepared.member_targets, true) {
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
            true,
        ) {
            CheckerOutcome::Complete(result) => {
                let (selection, selection_diagnostics) = result.into_parts();

                let has_reported_argument = has_reported_argument(
                    request,
                    types,
                    &references.deferred,
                    || type_diagnostics.errors().chain(references.diagnostics.errors()),
                    prepared_call,
                );

                let is_explained = has_reported_argument || has_recovered_member(request, types, prepared_call);

                // The error about the argument also says why the call doesn't give its callee a type.
                if has_reported_argument && !matches!(selection, CandidateSelection::Selected(_)) {
                    remove_missing_types(request, type_diagnostics, call_callee(request, prepared_call));
                }

                // No candidate can take an argument without a fixed size. The argument has its own error.
                let takes_unsized = call_arguments(request, prepared_call)
                    .filter_map(|argument| types.expression(argument))
                    .any(|argument| is_unsized(request.semantic_values(), argument.ty()));

                for diagnostic in selection_diagnostics {
                    let is_rejected = diagnostic.kind() == DiagnosticKind::CheckingNoApplicableCandidate;

                    if takes_unsized
                        && (is_rejected || diagnostic.kind() == DiagnosticKind::CheckingIncompatibleCandidate)
                    {
                        continue;
                    }

                    // Nothing says what the call needs while its callee or an argument has no type.
                    let is_unexplained = matches!(
                        materialized.rejection_hint,
                        None | Some(CandidateRejection::GenericArguments(_))
                    );

                    if is_unexplained && is_rejected && is_explained {
                        continue;
                    }

                    // The call would have given its callee and its arguments their types.
                    remove_missing_types(
                        request,
                        type_diagnostics,
                        call_callee(request, prepared_call).chain(call_arguments(request, prepared_call)),
                    );

                    diagnostics.add(match materialized.rejection_hint {
                        Some(rejection) => explained(request, diagnostic, rejection)?,
                        None => diagnostic,
                    });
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

/// Removes the errors about some expressions of a call that have no type because the call selects no candidate.
fn remove_missing_types<C>(
    request: CheckerUnitView<'_, C>,
    type_diagnostics: &mut DiagnosticBag,
    expressions: impl IntoIterator<Item = bray_bound_tree::BoundExpressionId>,
) where
    C: CheckerRequestContext + ?Sized,
{
    let spans = expressions
        .into_iter()
        .map(|expression| Some(crate::diagnostic::expression_span(request, expression)))
        .collect::<Vec<_>>();

    let is_missing_type = |diagnostic: &Diagnostic| {
        diagnostic.kind() == DiagnosticKind::CheckingCannotInferExpressionType
            && spans.contains(&diagnostic.primary_span())
    };

    if type_diagnostics.iter().any(is_missing_type) {
        *type_diagnostics = std::mem::take(type_diagnostics)
            .into_iter()
            .filter(|diagnostic| !is_missing_type(diagnostic))
            .collect();
    }
}

fn call_callee<C>(
    request: CheckerUnitView<'_, C>,
    prepared: &PreparedCall,
) -> impl Iterator<Item = bray_bound_tree::BoundExpressionId>
where
    C: CheckerRequestContext + ?Sized,
{
    let callee = match request.view().expression(prepared.expression) {
        Some(BoundExpression::Call(call)) => Some(call.callee()),
        _ => None,
    };

    callee.into_iter()
}

fn call_arguments<'unit, C>(
    request: CheckerUnitView<'unit, C>,
    prepared: &PreparedCall,
) -> impl Iterator<Item = bray_bound_tree::BoundExpressionId> + 'unit
where
    C: CheckerRequestContext + ?Sized,
{
    let arguments = match request.view().expression(prepared.expression) {
        Some(BoundExpression::Call(call)) => call.arguments(),
        _ => &[],
    };

    arguments.iter().map(bray_bound_tree::BoundArgument::expression)
}

/// Whether a call names a member that has no type. The error about the member says why.
fn has_recovered_member<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedCall,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Call(call)) = request.view().expression(prepared.expression) else {
        return false;
    };

    matches!(request.view().expression(call.callee()), Some(BoundExpression::MemberAccess(_)))
        && types.expression(call.callee()).is_some_and(|result| result.is_recovered())
}

/// Whether an argument of a call has no type because of an error that is already reported.
fn has_reported_argument<'diagnostics, C, Errors>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    untyped_names: &BTreeSet<BoundExpressionId>,
    errors: impl Fn() -> Errors,
    prepared: &PreparedCall,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
    Errors: Iterator<Item = &'diagnostics Diagnostic>,
{
    let is_recovered = |id| types.expression(id).is_none_or(|result| result.is_recovered());

    // Name binding reports what it could not bind. A name that could be a variant is reported when no type is found
    // that has the variant, and a member when nothing has it.
    let has_reported_name = |id| match request.view().expression(id) {
        Some(BoundExpression::UnqualifiedVariant(_) | BoundExpression::MemberAccess(_)) => is_recovered(id),
        bound => bound.is_some_and(BoundExpression::is_recovered),
    };

    call_arguments(request, prepared).any(|argument| {
        has_reported_name(argument)
            || matches!(request.view().expression(argument), Some(BoundExpression::Call(call)) if has_reported_name(call.callee()))
            || is_recovered(argument)
                && (names_any(request, argument, untyped_names) || has_reported_part(request, argument, errors()))
    })
}

/// Whether an expression is one of some names, or has one of them in it.
fn names_any<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    names: &BTreeSet<BoundExpressionId>,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    names.iter().any(|name| {
        std::iter::successors(Some(*name), |part| request.view().expression_parent(*part))
            .any(|whole| whole == expression)
    })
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

            Diagnostic::new(DiagnosticKind::CheckingTypeConditionNotSatisfied, SeverityKind::Error)
                .with_arg(DiagnosticArg::actual_type(crate::diagnostic_type(request.context(), subject)?))
                .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition)))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeCondition, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::CallNeedsTypeCondition))
        }
        CandidateRejection::GenericArguments(InferenceFailure::UntypedArgument) => diagnostic,
        CandidateRejection::GenericArguments(InferenceFailure::Undecided(parameter)) => {
            let span = diagnostic.primary_span().expect("a call without candidates has a span");

            let DiagnosticType::TypeParameter(name) =
                crate::diagnostic::diagnostic_generic_parameter(request.context(), parameter.into_any())?
            else {
                return Ok(diagnostic);
            };

            Diagnostic::new(DiagnosticKind::CheckingUndecidedGenericArgument, SeverityKind::Error)
                .with_arg(DiagnosticArg::referenced_name(name))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UndecidedGenericArgument, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::WriteGenericArguments))
        }
        CandidateRejection::GenericArguments(InferenceFailure::Unmatched { argument, parameter, actual }) => {
            let span = crate::diagnostic::expression_span(request, argument);

            Diagnostic::new(DiagnosticKind::CheckingIncompatibleExpressionType, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::IncompatibleExpressionType, span))
                .with_arg(DiagnosticArg::expected_type(crate::diagnostic_type(
                    request.context(),
                    parameter,
                )?))
                .with_arg(DiagnosticArg::actual_type(crate::diagnostic_type(request.context(), actual)?))
        }
    })
}

fn select_prepared_call<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedCall,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    candidates: &[CallableCandidate],
    is_final: bool,
) -> CheckerOutcome<CandidateSelection<bray_bound_tree::SelectedCall>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let input = match call_selection_request(request, types, prepared, member_targets, candidates) {
        Ok(input) => input.with_final_types(is_final),
        Err(CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    };

    crate::typing::selection::select_callable_candidates(request, types, &input, candidates)
}

/// Returns what the selection of one of `candidates` needs. The candidates themselves stay outside the request.
pub(super) fn call_selection_request<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &PreparedCall,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    candidates: &[CallableCandidate],
) -> CheckerQueryResult<CallableSelectionRequest, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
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
        .filter(|receiver| !is_qualifier(request, member_targets, *receiver))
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
        [],
    )
    .with_formed_views(formed_views(request, types, call.arguments(), candidates)?))
}
