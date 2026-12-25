use std::{borrow::Cow, collections::BTreeMap};

use bray_bound_tree::{BoundCallableTarget, BoundExpression, BoundExpressionId, BoundResolvedCall};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{GenericConstraintsQuery, GenericTypeConstraintsQuery, ImplementationSelection, TypeData, TypeId};

use super::super::generic_inference::infer_call_generic_arguments;
use super::super::template::{
    TemplateResolution, call_result, candidate_state, resolve_declaration_candidate_with_arguments,
    resolve_generic_arguments, resolve_open_declaration_candidate, resolve_open_predicate_candidate,
    resolve_predicate_candidate_with_arguments,
};
use crate::typing::inference::SessionProgress;
use crate::{
    CallableCandidate, CallableSelectionRequest, CheckerQueryError, CheckerQueryResult, CheckerRequestContext,
    CheckerSemanticQueryProvider, CheckerUnitView,
};
use bray_bound_tree::CallableCandidateTemplate;

use super::constraints::admit_candidate;
use super::prepare::PreparedCall;

pub(super) struct MaterializedCallCandidates<'prepared> {
    pub(super) candidates: Cow<'prepared, [CallableCandidate]>,
    pub(super) diagnostics: DiagnosticBag,
    /// The hint for a call whose candidates were all left out, from the first candidate whose disproven constraints
    /// have one, such as an integer arithmetic policy called with a type that isn't an integer type.
    pub(super) rejection_hint: Option<super::constraints::CandidateRejection>,
}

impl<'prepared> MaterializedCallCandidates<'prepared> {
    fn new<C: CheckerRequestContext + ?Sized>(
        request: CheckerUnitView<'_, C>,
        expression: BoundExpressionId,
        candidates: Cow<'prepared, [CallableCandidate]>,
        mut diagnostics: DiagnosticBag,
        rejection_hint: Option<super::constraints::CandidateRejection>,
    ) -> Self {
        crate::diagnostic::anchor_diagnostics(
            &mut diagnostics,
            bray_diagnostics::DiagnosticLabelKind::SelectionFailure,
            || Some(crate::diagnostic::expression_span(request, expression)),
        );

        Self { candidates, diagnostics, rejection_hint }
    }
}

pub(super) fn dependency_progress<T, Upstream>(
    result: CheckerQueryResult<T, Upstream>,
) -> Result<SessionProgress<T>, CheckerQueryError<Upstream>> {
    match result {
        Ok(value) => Ok(SessionProgress::Complete(value)),
        Err(CheckerQueryError::Cancelled) => Ok(SessionProgress::Cancelled),
        Err(CheckerQueryError::Upstream(error)) => Err(CheckerQueryError::Upstream(error)),
    }
}

fn member_candidate_templates(member: &bray_bound_tree::MemberTarget) -> Vec<CallableCandidateTemplate> {
    let predicate = member.predicate_template().cloned().map(CallableCandidateTemplate::Predicate);

    member
        .callable_templates()
        .iter()
        .cloned()
        .map(|template| {
            CallableCandidateTemplate::Declaration(
                bray_bound_tree::CallableDeclarationCandidateTemplate::from_declaration(
                    template,
                    bray_bound_tree::CallableCandidateTemplateState::Visible,
                ),
            )
        })
        .chain(predicate)
        .collect()
}

pub(super) fn materialize_call_candidates<'prepared, C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    prepared: &'prepared PreparedCall,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    is_final: bool,
) -> CheckerQueryResult<Option<MaterializedCallCandidates<'prepared>>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let Some(BoundExpression::Call(call)) = request.view().expression(prepared.expression) else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in materialize_call_candidates"
        );
    };

    let member = member_targets.get(&call.callee());

    let member_templates = member.map(member_candidate_templates).unwrap_or_default();
    let from_member = member.is_some_and(bray_bound_tree::MemberTarget::is_overload) || !member_templates.is_empty();

    let mut rejection_hint = prepared.rejection_hint;

    if prepared.generic_candidates.is_empty() && prepared.values.is_empty() && !from_member {
        return Ok(Some(MaterializedCallCandidates::new(
            request,
            prepared.expression,
            Cow::Borrowed(&prepared.candidates),
            DiagnosticBag::new(),
            rejection_hint,
        )));
    }

    let mut candidates = if from_member {
        Vec::new()
    } else {
        prepared.candidates.clone()
    };

    let mut diagnostics = DiagnosticBag::new();

    let templates = if from_member {
        &member_templates
    } else {
        &prepared.generic_candidates
    };

    // With several candidates, the reason of one of them doesn't say what is wrong with the call.
    let is_only_candidate = templates.len() == 1 && candidates.is_empty() && prepared.values.is_empty();

    for template in templates {
        let arguments = match template {
            CallableCandidateTemplate::Declaration(template) => template.generic_arguments(),
            CallableCandidateTemplate::Predicate(template) => template.generic_arguments(),
            CallableCandidateTemplate::Value(_) => {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in materialize_call_candidates"
                );
            }
        };

        let TemplateResolution::Resolved(mut explicit) =
            resolve_generic_arguments(request, arguments, &mut diagnostics)?
        else {
            continue;
        };

        let (parameters, open) = match template {
            CallableCandidateTemplate::Declaration(template) => {
                // A member of `impl Owner<u32>` doesn't exist for every `Owner<T>`.
                let Some(TemplateResolution::Resolved(open)) =
                    resolve_open_declaration_candidate(request, template, &explicit, &mut diagnostics)?
                else {
                    continue;
                };

                (template.generic().parameters(), open)
            }
            CallableCandidateTemplate::Predicate(template) => (
                template.generic().parameters(),
                resolve_open_predicate_candidate(request, template, &explicit, &mut diagnostics)?,
            ),
            CallableCandidateTemplate::Value(_) => {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in materialize_call_candidates"
                );
            }
        };

        let Some(parameters) = parameters.get(explicit.len()..) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in materialize_call_candidates"
            );
        };

        let inferred =
            match infer_call_generic_arguments(request, prepared.expression, &open, parameters, types, is_final) {
                Ok(inferred) => inferred,
                Err(failure) => {
                    if is_only_candidate {
                        rejection_hint = Some(super::constraints::CandidateRejection::GenericArguments(failure));
                    }

                    continue;
                }
            };

        explicit.extend(inferred.arguments);

        let resolved = match template {
            CallableCandidateTemplate::Declaration(template) => resolve_declaration_candidate_with_arguments(
                request,
                template,
                explicit,
                inferred.choices,
                &mut diagnostics,
            )?,
            CallableCandidateTemplate::Predicate(template) => Some(resolve_predicate_candidate_with_arguments(
                request,
                template,
                explicit,
                inferred.choices,
                &mut diagnostics,
            )?),
            CallableCandidateTemplate::Value(_) => {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in materialize_call_candidates"
                );
            }
        };

        let Some(TemplateResolution::Resolved(candidate)) = resolved else {
            continue;
        };

        let candidate = with_member_selection(request, candidate, member);

        admit_candidate(request, candidate, &mut candidates, &mut rejection_hint, &mut diagnostics)?;
    }

    if prepared.values.is_empty() || from_member {
        return Ok(Some(MaterializedCallCandidates::new(
            request,
            prepared.expression,
            Cow::Owned(CallableSelectionRequest::canonical_candidates(candidates)),
            diagnostics,
            rejection_hint,
        )));
    }

    let Some(callee_type) = types.expression(call.callee()) else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in materialize_call_candidates"
        );
    };

    if callee_type.is_recovered() {
        return Ok(None);
    }

    let data = request.semantic_values().type_data(callee_type.ty());

    let TypeData::Callable(callable) = data else {
        return Ok(Some(MaterializedCallCandidates::new(
            request,
            prepared.expression,
            Cow::Owned(candidates),
            diagnostics,
            rejection_hint,
        )));
    };

    let result = call_result(request, callable, callable.result());

    let target = match &prepared.anonymous_target {
        Some((anonymous, _)) => BoundCallableTarget::Anonymous(*anonymous),
        None => member
            .and_then(bray_bound_tree::MemberTarget::callable_instance)
            .map(|instance| member_call_target(instance, member, callee_type.ty()))
            .unwrap_or(BoundCallableTarget::Indirect(callee_type.ty())),
    };

    let witnesses = member
        .into_iter()
        .flat_map(bray_bound_tree::MemberTarget::witnesses)
        .map(|witness| witness.witness());

    let mut resolution = BoundResolvedCall::new(target, witnesses, result);

    if let Some((_, unit)) = &prepared.anonymous_target {
        resolution = resolution.with_anonymous_body(unit.clone(), callee_type.ty());
    }

    // Each materialized value candidate owns its reusable resolved-call description.
    for template in &prepared.values {
        let state = candidate_state(template.state());

        let candidate = match member.and_then(bray_bound_tree::MemberTarget::callable_signature) {
            Some(signature) => CallableCandidate::value(
                template.value(),
                resolution.clone(),
                callee_type.ty(),
                callable.result(),
                state,
            )
            .with_declaration(
                signature.clone(),
                member
                    .into_iter()
                    .flat_map(bray_bound_tree::MemberTarget::callable_defaults)
                    .copied(),
            ),
            None => CallableCandidate::value(
                template.value(),
                resolution.clone(),
                callee_type.ty(),
                callable.result(),
                state,
            ),
        };

        let candidate = with_member_selection(request, candidate, member);

        admit_candidate(request, candidate, &mut candidates, &mut rejection_hint, &mut diagnostics)?;
    }

    Ok(Some(MaterializedCallCandidates::new(
        request,
        prepared.expression,
        Cow::Owned(CallableSelectionRequest::canonical_candidates(candidates)),
        diagnostics,
        rejection_hint,
    )))
}

/// Gives a candidate what the selection of its member already decided: the trait that the call dispatches through and the
/// implementation that provides the member.
fn with_member_selection<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    candidate: CallableCandidate,
    member: Option<&bray_bound_tree::MemberTarget>,
) -> CallableCandidate {
    let Some(member) = member else {
        return candidate;
    };

    let candidate = match member.trait_dispatch() {
        Some(dispatch) => candidate.with_trait_dispatch(request.semantic_values(), dispatch),
        None => candidate,
    };

    candidate.with_implementation_selections(member.witnesses().iter().map(|witness| {
        crate::ImplementationSelectionEvidence::new(
            witness.requirement(),
            ImplementationSelection::Selected(witness.witness()),
        )
    }))
}

fn member_call_target(
    instance: bray_symbols::CallableInstanceData,
    member: Option<&bray_bound_tree::MemberTarget>,
    ty: TypeId,
) -> BoundCallableTarget {
    match member.and_then(bray_bound_tree::MemberTarget::trait_view_dispatch) {
        Some(dispatch) => BoundCallableTarget::TraitView {
            member: instance,
            slot: dispatch.method,
            defaults: dispatch.defaults,
            ty,
        },
        None => BoundCallableTarget::Declaration(instance),
    }
}
