use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundExpression, BoundExpressionId, SelectionKind, SemanticSelection, SemanticSelectionEntry};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{GenericConstraintsQuery, GenericTypeConstraintsQuery};

use super::super::built_in_operator::PreparedBuiltInOperator;
use super::super::template::{TemplateResolution, resolve_declaration_candidate, resolve_predicate_candidate};
use crate::typing::inference::SessionProgress;
use crate::{
    CallableCandidate, CallableSelectionRequest, CheckerQueryError, CheckerRequestContext,
    CheckerSemanticQueryProvider, CheckerUnitView, NestedCallableEvidence,
};
use bray_bound_tree::{
    CallableCandidateTemplate, CallableCandidateTemplates, CallableValueCandidateTemplate, CandidateAbsence,
    ExpressionCandidateSet,
};

use super::constraints::admit_candidate;
use super::expectation::{defer_callable_selection, nested_callable_target};
use super::materialize::dependency_progress;
use super::resolved::ResolvedTemplates;

pub(super) fn invalid_selection_input<Upstream>() -> CheckerQueryError<Upstream> {
    panic!(
        "Semantic-selection inputs do not describe the requested bound unit or operation category. in invalid_selection_input"
    )
}

pub(super) struct PreparedCall {
    pub(super) expression: BoundExpressionId,
    pub(super) candidates: Vec<CallableCandidate>,
    pub(super) generic_candidates: Vec<CallableCandidateTemplate>,
    pub(super) values: Vec<CallableValueCandidateTemplate>,
    pub(super) anonymous_target: Option<(bray_symbols::AnonymousCallableSymbolId, bray_bound_tree::BoundUnitKey)>,
    /// The hint for a call whose candidates were all left out, from the first candidate whose disproven constraints
    /// have one, such as an integer arithmetic policy called with a type that isn't an integer type.
    pub(super) rejection_hint: Option<super::constraints::CandidateRejection>,
    /// What the earlier checks of the call resolved.
    pub(super) resolved: RefCell<ResolvedTemplates>,
}

/// The calls and operators of one unit. Every check of the unit or of a part of it uses them.
pub(in crate::typing::expression) struct PreparedExpressions {
    calls: Vec<PreparedCall>,
    built_in_operators: Vec<PreparedBuiltInOperator>,
    deferred: BTreeSet<BoundExpressionId>,
    diagnostics: DiagnosticBag,
}

impl PreparedExpressions {
    /// Selects what belongs to some of the expressions, which have to be in ascending order.
    pub(in crate::typing::expression) fn select(&self, expressions: &[BoundExpressionId]) -> SelectedExpressions<'_> {
        SelectedExpressions {
            calls: items_of(&self.calls, expressions, |call| call.expression).collect(),
            built_in_operators: items_of(&self.built_in_operators, expressions, |operation| operation.expression())
                .copied()
                .collect(),
            member_targets: BTreeMap::new(),
            deferred: expressions
                .iter()
                .copied()
                .filter(|expression| self.deferred.contains(expression))
                .collect(),
        }
    }

    pub(in crate::typing::expression) const fn diagnostics(&self) -> &DiagnosticBag {
        &self.diagnostics
    }
}

/// The items of some expressions. Both the items and the expressions are in ascending order.
fn items_of<'items, T>(
    items: &'items [T],
    expressions: &[BoundExpressionId],
    expression: impl Fn(&T) -> BoundExpressionId,
) -> impl Iterator<Item = &'items T> {
    expressions.iter().filter_map(move |selected| {
        let index = items.binary_search_by_key(selected, &expression).ok()?;

        Some(&items[index])
    })
}

/// The calls and operators that one check decides.
pub(in crate::typing::expression) struct SelectedExpressions<'prepared> {
    pub(super) calls: Vec<&'prepared PreparedCall>,
    built_in_operators: Vec<PreparedBuiltInOperator>,
    pub(super) member_targets: BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    deferred: BTreeSet<BoundExpressionId>,
}

impl SelectedExpressions<'_> {
    pub(in crate::typing::expression) fn defer(&mut self, expressions: impl IntoIterator<Item = BoundExpressionId>) {
        self.deferred.extend(expressions);
    }

    pub(in crate::typing::expression) const fn deferred(&self) -> &BTreeSet<BoundExpressionId> {
        &self.deferred
    }

    pub(in crate::typing::expression) fn deferred_mut(&mut self) -> &mut BTreeSet<BoundExpressionId> {
        &mut self.deferred
    }

    pub(in crate::typing::expression) fn add_operation_selections(&mut self, selections: &[SemanticSelectionEntry]) {
        self.member_targets.extend(selections.iter().filter_map(|entry| {
            let SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Member(target)) = entry.selection()
            else {
                return None;
            };

            Some((entry.expression(), target.clone()))
        }));
    }

    pub(in crate::typing::expression) fn built_in_operators(&self) -> &[PreparedBuiltInOperator] {
        &self.built_in_operators
    }
}

pub(in crate::typing::expression) fn prepare_calls<C>(
    request: CheckerUnitView<'_, C>,
    nested_callables: &[NestedCallableEvidence],
    candidate_sets: &[ExpressionCandidateSet],
) -> Result<SessionProgress<PreparedExpressions>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let immutable_initializers = request.unit().tree().immutable_initializers();
    let mut calls = Vec::new();
    let mut built_in_operators = Vec::new();
    let mut deferred = BTreeSet::new();
    let mut all_diagnostics = DiagnosticBag::new();

    for candidate_set in candidate_sets {
        if request.is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        let Some(expression) = request.view().expression(candidate_set.expression()) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in prepare_calls"
            );
        };

        if matches!(candidate_set, ExpressionCandidateSet::Callable(_))
            && matches!(expression, BoundExpression::ErrorCall(_))
        {
            if defer_callable_selection(request, candidate_set.expression(), &mut deferred)?.is_cancelled() {
                return Ok(SessionProgress::Cancelled);
            }

            continue;
        }

        let mut diagnostics = DiagnosticBag::new();

        match candidate_set {
            ExpressionCandidateSet::Callable(CallableCandidateTemplates::Present { expression, candidates }) => {
                let mut resolved = Vec::with_capacity(candidates.len());
                let mut generic_candidates = Vec::new();
                let mut values = Vec::new();
                let mut defer_call = false;
                let mut rejection_hint = None;

                // Deferred inference retains these Arc-backed templates after this borrowed input.
                for candidate in candidates.iter() {
                    if request.is_cancelled() {
                        return Ok(SessionProgress::Cancelled);
                    }

                    match candidate {
                        CallableCandidateTemplate::Declaration(candidate)
                            if candidate.generic_arguments().len() < candidate.generic().parameters().len() =>
                        {
                            generic_candidates.push(CallableCandidateTemplate::Declaration(candidate.clone()));
                        }
                        CallableCandidateTemplate::Declaration(candidate) => {
                            let materialized = match dependency_progress(resolve_declaration_candidate(
                                request,
                                candidate,
                                &mut diagnostics,
                            ))? {
                                SessionProgress::Complete(materialized) => materialized,
                                SessionProgress::Cancelled => {
                                    return Ok(SessionProgress::Cancelled);
                                }
                            };

                            let Some(materialized) = materialized else {
                                continue;
                            };

                            defer_call |= prepare_resolved_candidate(
                                request,
                                materialized,
                                &mut resolved,
                                &mut rejection_hint,
                                &mut diagnostics,
                            )?;
                        }
                        CallableCandidateTemplate::Predicate(candidate)
                            if candidate.generic_arguments().len() < candidate.generic().parameters().len() =>
                        {
                            generic_candidates.push(CallableCandidateTemplate::Predicate(candidate.clone()));
                        }
                        CallableCandidateTemplate::Predicate(candidate) => {
                            let materialized = resolve_predicate_candidate(request, candidate, &mut diagnostics)?;

                            defer_call |= prepare_resolved_candidate(
                                request,
                                materialized,
                                &mut resolved,
                                &mut rejection_hint,
                                &mut diagnostics,
                            )?;
                        }
                        CallableCandidateTemplate::Value(candidate) => values.push(*candidate),
                    }
                }

                if defer_call {
                    if defer_callable_selection(request, *expression, &mut deferred)?.is_cancelled() {
                        return Ok(SessionProgress::Cancelled);
                    }
                } else {
                    calls.push(PreparedCall {
                        expression: *expression,
                        candidates: CallableSelectionRequest::canonical_candidates(resolved),
                        generic_candidates,
                        values,
                        anonymous_target: nested_callable_target(
                            request,
                            *expression,
                            nested_callables,
                            &immutable_initializers,
                        )?,
                        rejection_hint,
                        resolved: RefCell::default(),
                    });
                }
            }
            ExpressionCandidateSet::Callable(CallableCandidateTemplates::Absent {
                expression,
                reason: CandidateAbsence::EmptyOverload,
            }) => calls.push(PreparedCall {
                expression: *expression,
                candidates: Vec::new(),
                generic_candidates: Vec::new(),
                values: Vec::new(),
                anonymous_target: None,
                rejection_hint: None,
                resolved: RefCell::default(),
            }),
            ExpressionCandidateSet::Callable(CallableCandidateTemplates::Absent {
                expression,
                reason: CandidateAbsence::UnavailableDeclarationSemantics,
            }) if member_callee(request, *expression).is_some() => {
                let callee = member_callee(request, *expression).unwrap_or_else(|| {
                    panic!("prepare_calls requires selected member callee, expression: {expression:?}")
                });

                calls.push(PreparedCall {
                    expression: *expression,
                    candidates: Vec::new(),
                    generic_candidates: Vec::new(),
                    values: vec![CallableValueCandidateTemplate::new(
                        bray_bound_tree::DeclaredValueTypeTerm::Expression(callee),
                        bray_bound_tree::CallableCandidateTemplateState::Visible,
                    )],
                    anonymous_target: None,
                    rejection_hint: None,
                    resolved: RefCell::default(),
                });
            }
            ExpressionCandidateSet::Callable(CallableCandidateTemplates::Absent { expression, .. }) => {
                if defer_callable_selection(request, *expression, &mut deferred)?.is_cancelled() {
                    return Ok(SessionProgress::Cancelled);
                }
            }
            ExpressionCandidateSet::Operation(source) => {
                if source.kind() == SelectionKind::Operator
                    && let Some(operator) =
                        PreparedBuiltInOperator::for_expression(request.view(), source.expression(), expression)
                {
                    built_in_operators.push(operator);
                } else if !matches!(expression, BoundExpression::BoxConstruction(_)) {
                    deferred.insert(source.expression());
                }
            }
            ExpressionCandidateSet::NotApplicable(_) => {}
        }

        crate::diagnostic::anchor_diagnostics(
            &mut diagnostics,
            bray_diagnostics::DiagnosticLabelKind::SelectionFailure,
            || Some(crate::diagnostic::expression_span(request, candidate_set.expression())),
        );

        all_diagnostics.extend(diagnostics);
    }

    calls.sort_unstable_by_key(|call| call.expression);
    built_in_operators.sort_unstable_by_key(|operation| operation.expression());

    Ok(SessionProgress::Complete(PreparedExpressions {
        calls,
        built_in_operators,
        deferred,
        diagnostics: all_diagnostics,
    }))
}

fn prepare_resolved_candidate<C>(
    request: CheckerUnitView<'_, C>,
    materialized: TemplateResolution<CallableCandidate>,
    resolved: &mut Vec<CallableCandidate>,
    rejection_hint: &mut Option<super::constraints::CandidateRejection>,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let TemplateResolution::Resolved(candidate) = materialized else {
        return Ok(true);
    };

    admit_candidate(request, candidate, resolved, rejection_hint, diagnostics)?;

    Ok(false)
}

fn member_callee<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> Option<BoundExpressionId>
where
    C: CheckerRequestContext + ?Sized,
{
    let BoundExpression::Call(call) = request.view().expression(expression)? else {
        return None;
    };

    matches!(
        request.view().expression(call.callee()),
        Some(BoundExpression::MemberAccess(_) | BoundExpression::TraitQualifiedMember(_))
    )
    .then_some(call.callee())
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{BoundUnitId, ExpressionCandidateSet};

    use super::prepare_calls;
    use crate::CheckerUnitView;
    use crate::test_support::{TestCheckerContext, callable_entry, integer_expression_unit};

    #[test]
    fn candidate_preparation_observes_cancellation_between_expression_sets() {
        let (unit, expressions) = integer_expression_unit(BoundUnitId::new(93), 32);

        let candidates = expressions
            .iter()
            .copied()
            .map(ExpressionCandidateSet::NotApplicable)
            .collect::<Vec<_>>();

        let context = TestCheckerContext::cancelling_after(8);
        let semantic_context = callable_entry(unit.key());

        let request = CheckerUnitView::new(&unit, &semantic_context, &context);

        let result = prepare_calls(request, &[], &candidates);

        assert!(matches!(result, Ok(crate::typing::inference::SessionProgress::Cancelled)));
    }
}
