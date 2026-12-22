use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundExpression, CheckedSemanticSelections, DeclaredValueTypeTemplates, SelectedIterationSource, SemanticSelection,
    SemanticSelectionEntry,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableSignatureQuery, GenericConstraintsQuery, GenericTypeConstraintsQuery, StructFieldTypeQuery,
    UnionPayloadFieldTypeQuery,
};

use super::built_in_operator;
use super::candidate::{PreparedExpressions, converge, final_selections, prepare_calls};
use super::declared::{PreparedDeclaredTypes, defer_return_operands, prepare_declared_types};
use super::pattern_reference::{
    PreparedPatternReferences, expression_uses_pattern_binding, pattern_binding_reference_expressions,
    prepare_pattern_binding_references, resolved_pattern_binding_evidence,
};
use crate::expression::check_literal_values;
use crate::type_check::{ExpressionTypeSession, SessionProgress, finish_expression_types_with_deferred};
use crate::unit::assert_unit_inputs;
use crate::{
    CheckerOutcome, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView, ExpressionTypeEvidence,
    NestedCallableEvidence, PatternCheckInput,
};
use bray_bound_tree::ExpressionCandidateSet;

pub(crate) fn check_expression_semantics<C>(
    request: CheckerUnitView<'_, C>,
    declared_types: &DeclaredValueTypeTemplates,
    nested_callables: &[NestedCallableEvidence],
    candidate_sets: &[ExpressionCandidateSet],
    pattern_input: &PatternCheckInput,
    operation_input: &crate::ExpressionTypeInput,
) -> CheckerOutcome<
    (
        bray_bound_tree::CheckedExpressionTypes,
        CheckedSemanticSelections,
        bray_bound_tree::CheckedLiteralValues,
    ),
    C::UpstreamError,
>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + CheckerSemanticQueryProvider<StructFieldTypeQuery>
        + CheckerSemanticQueryProvider<UnionPayloadFieldTypeQuery>
        + ?Sized,
{
    assert_unit_inputs(
        request,
        [("declared value types", (declared_types.unit(), declared_types.kind()))],
    );

    // Provisional checks need an owned enrichment while the caller retains its reusable input.
    let pattern_input = pattern_input.clone().with_declared_pattern_types(declared_types);

    let pending = pattern_binding_reference_expressions(request);

    if pending.is_empty() {
        return check_expression_semantics_once(
            request,
            declared_types,
            nested_callables,
            candidate_sets,
            PreparedPatternReferences::default(),
            operation_input,
        );
    }

    let dependencies = super::pattern_reference::binding_type_dependencies(request, &pending);
    let mut evidence = Vec::new();
    let mut deferred = pending.clone();

    let provisional_patterns = loop {
        let types = match check_provisional_expression_types(
            request,
            declared_types,
            nested_callables,
            candidate_sets,
            &evidence,
            &deferred,
            operation_input,
        ) {
            CheckerOutcome::Complete(result) => result.into_parts().0,
            CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
            CheckerOutcome::UpstreamFailure(error) => {
                return CheckerOutcome::UpstreamFailure(error);
            }
        };

        let patterns = match crate::pattern::check_patterns(request, &types, &pattern_input) {
            CheckerOutcome::Complete(result) => result.into_parts().0,
            CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
            CheckerOutcome::UpstreamFailure(error) => {
                return CheckerOutcome::UpstreamFailure(error);
            }
        };

        let resolved = resolved_pattern_binding_evidence(request, &patterns, &deferred, &dependencies);

        if resolved.is_empty() {
            break patterns;
        }

        for entry in resolved {
            deferred.remove(&entry.expression());
            evidence.push(entry);
        }
    };

    let prepared = prepare_pattern_binding_references(request, &provisional_patterns, pending);

    check_expression_semantics_once(
        request,
        declared_types,
        nested_callables,
        candidate_sets,
        prepared,
        operation_input,
    )
}

fn check_provisional_expression_types<C>(
    request: CheckerUnitView<'_, C>,
    declared_types: &DeclaredValueTypeTemplates,
    nested_callables: &[NestedCallableEvidence],
    candidate_sets: &[ExpressionCandidateSet],
    evidence: &[ExpressionTypeEvidence],
    deferred: &BTreeSet<bray_bound_tree::BoundExpressionId>,
    operation_input: &crate::ExpressionTypeInput,
) -> CheckerOutcome<bray_bound_tree::CheckedExpressionTypes, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let (session, prepared) = match prepare_expression_check(
        request,
        declared_types,
        nested_callables,
        candidate_sets,
        evidence,
        deferred,
        operation_input,
    ) {
        Ok(SessionProgress::Complete(prepared)) => prepared,
        Ok(SessionProgress::Cancelled) => return CheckerOutcome::Cancelled,
        Err(error) => return CheckerOutcome::from_query_error(error),
    };

    finish_expression_types_with_deferred(request, session, prepared.deferred(), &[])
}

fn check_expression_semantics_once<C>(
    request: CheckerUnitView<'_, C>,
    declared_types: &DeclaredValueTypeTemplates,
    nested_callables: &[NestedCallableEvidence],
    candidate_sets: &[ExpressionCandidateSet],
    supplemental: PreparedPatternReferences,
    operation_input: &crate::ExpressionTypeInput,
) -> CheckerOutcome<
    (
        bray_bound_tree::CheckedExpressionTypes,
        CheckedSemanticSelections,
        bray_bound_tree::CheckedLiteralValues,
    ),
    C::UpstreamError,
>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let (session, prepared) = match prepare_expression_check(
        request,
        declared_types,
        nested_callables,
        candidate_sets,
        &supplemental.evidence,
        &supplemental.deferred,
        operation_input,
    ) {
        Ok(SessionProgress::Complete(prepared)) => prepared,
        Ok(SessionProgress::Cancelled) => return CheckerOutcome::Cancelled,
        Err(error) => return CheckerOutcome::from_query_error(error),
    };

    finish_expression_check(
        request,
        session,
        prepared,
        supplemental.selections,
        supplemental.diagnostics,
        operation_input.iteration_sources(),
        operation_input.operation_selections(),
    )
}

fn prepare_expression_check<'view, C>(
    request: CheckerUnitView<'view, C>,
    declared_types: &DeclaredValueTypeTemplates,
    nested_callables: &[NestedCallableEvidence],
    candidate_sets: &[ExpressionCandidateSet],
    supplemental_evidence: &[ExpressionTypeEvidence],
    supplemental_deferred: &BTreeSet<bray_bound_tree::BoundExpressionId>,
    operation_input: &crate::ExpressionTypeInput,
) -> crate::CheckerQueryResult<SessionProgress<(ExpressionTypeSession<'view, C>, PreparedExpressions)>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let supplemental_types = nested_callables
        .iter()
        .map(NestedCallableEvidence::value_type)
        .cloned()
        .collect::<Vec<_>>();

    let Some(declared) = prepare_declared_types(request, declared_types, &supplemental_types)?.into_value() else {
        return Ok(SessionProgress::Cancelled);
    };

    let PreparedDeclaredTypes {
        input,
        deferred,
        unsupported_callable_result,
        diagnostics,
    } = declared;

    let Some(mut prepared) = prepare_calls(request, nested_callables, candidate_sets)?.into_value() else {
        return Ok(SessionProgress::Cancelled);
    };

    prepared.add_operation_selections(operation_input.operation_selections());

    prepared.add_diagnostics(&diagnostics);
    prepared.defer(deferred);
    prepared.defer(supplemental_deferred.iter().copied());

    // Resolved value operations have complete type evidence. A target such as `value.*` and a tuple element have only
    // that and no selection. Keep generic method callees deferred while their call instantiates the member's open
    // signature.
    let resolved = operation_input
        .operation_selections()
        .iter()
        .map(SemanticSelectionEntry::expression)
        .chain(operation_input.evidence().iter().map(|evidence| evidence.expression()));

    for expression in resolved {
        let is_callee = request
            .view()
            .expression_parent(expression)
            .and_then(|parent| request.view().expression(parent))
            .is_some_and(|parent| matches!(parent, BoundExpression::Call(call) if call.callee() == expression));

        if !is_callee {
            prepared.deferred_mut().remove(&expression);
        }
    }

    let Some(mut session) = ExpressionTypeSession::begin(request, operation_input.operation_selections()).into_value()
    else {
        return Ok(SessionProgress::Cancelled);
    };

    if unsupported_callable_result {
        defer_return_operands(request, session.expressions(), prepared.deferred_mut());
    }

    let replaced_evidence = input
        .evidence()
        .iter()
        .filter_map(|evidence| {
            expression_uses_pattern_binding(request, evidence.expression()).then_some(evidence.expression())
        })
        .collect::<BTreeSet<_>>();

    session.apply_input_replacing_evidence(&input, &replaced_evidence);
    session.apply_input(operation_input);

    for evidence in supplemental_evidence {
        session.add_evidence(evidence.expression(), evidence.ty());
    }

    built_in_operator::apply_evidence(request, prepared.built_in_operators(), &mut session);

    if converge(request, &prepared, &mut session)?.is_cancelled() {
        return Ok(SessionProgress::Cancelled);
    }

    apply_await_completion_evidence(request, &mut session);

    if session.apply_defaults().is_cancelled() || converge(request, &prepared, &mut session)?.is_cancelled() {
        return Ok(SessionProgress::Cancelled);
    }

    Ok(SessionProgress::Complete((session, prepared)))
}

fn apply_await_completion_evidence<C>(request: CheckerUnitView<'_, C>, session: &mut ExpressionTypeSession<'_, C>)
where
    C: CheckerRequestContext + ?Sized,
{
    let awaits = request
        .unit()
        .tree()
        .expressions()
        .filter_map(|(expression, node)| match node {
            BoundExpression::Await(awaited) => Some((expression, awaited.operand())),
            _ => None,
        })
        .collect::<Vec<_>>();

    for (expression, operand) in awaits {
        let Some(future) = session.expression_type(operand) else {
            continue;
        };

        let Some(completion) = request.available_compiler_known_symbols().unary_representation_argument(
            request.semantic_values(),
            RepresentationRole::Future,
            future.ty(),
        ) else {
            continue;
        };

        session.add_evidence(expression, completion);
    }
}

fn finish_expression_check<C>(
    request: CheckerUnitView<'_, C>,
    session: ExpressionTypeSession<'_, C>,
    prepared: PreparedExpressions,
    mut supplemental_selections: Vec<SemanticSelectionEntry>,
    supplemental_diagnostics: DiagnosticBag,
    iteration_sources: &[SelectedIterationSource],
    operation_selections: &[SemanticSelectionEntry],
) -> CheckerOutcome<
    (
        bray_bound_tree::CheckedExpressionTypes,
        CheckedSemanticSelections,
        bray_bound_tree::CheckedLiteralValues,
    ),
    C::UpstreamError,
>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let type_result =
        match finish_expression_types_with_deferred(request, session, prepared.deferred(), iteration_sources) {
            CheckerOutcome::Complete(result) => result,
            CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
            CheckerOutcome::UpstreamFailure(error) => {
                return CheckerOutcome::UpstreamFailure(error);
            }
        };

    let (types, mut type_diagnostics) = type_result.into_parts();

    let selected = final_selections(request, &types, &mut type_diagnostics, &supplemental_diagnostics, &prepared);

    let (mut entries, selection_diagnostics) = match selected {
        Ok(Some(result)) => result,
        Ok(None) => return CheckerOutcome::Cancelled,
        Err(error) => return CheckerOutcome::from_query_error(error),
    };

    let (mut propagation_entries, propagation_diagnostics) =
        match crate::selection::select_propagations(request, &types) {
            Ok(Some(result)) => result,
            Ok(None) => return CheckerOutcome::Cancelled,
            Err(error) => return CheckerOutcome::from_query_error(error),
        };

    entries.append(&mut propagation_entries);
    entries.append(&mut supplemental_selections);

    entries.retain(|entry| {
        !operation_selections
            .iter()
            .any(|operation| operation.expression() == entry.expression())
    });

    entries.extend(operation_selections.iter().cloned());

    // The operations selected since then can give a source its exact type. Discovery then selects its iteration again.
    entries.extend(
        iteration_sources
            .iter()
            .filter(|selection| {
                types
                    .expression(selection.source())
                    .is_some_and(|source| source.ty() == selection.source_type())
            })
            .map(|selection| {
                SemanticSelectionEntry::new(selection.expression(), SemanticSelection::Iteration(selection.clone()))
            }),
    );

    let selections = match CheckedSemanticSelections::try_new(request.unit(), &types, entries) {
        Ok(selections) => selections,
        Err(error) => {
            panic!(
                "Construction of the final semantic-selection table rejected one exact relationship. in finish_expression_check, value0: {:?}",
                error
            );
        }
    };

    let literal_result = match check_literal_values(request, &types) {
        CheckerOutcome::Complete(result) => result,
        CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
        CheckerOutcome::UpstreamFailure(error) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    };

    let (literal_values, literal_diagnostics) = literal_result.into_parts();

    let asynchronous_diagnostics = crate::asynchronous::check_asynchronous_operations(request, &selections);

    CheckerOutcome::complete(
        (types, selections, literal_values),
        type_diagnostics
            .merged(&selection_diagnostics)
            .merged(&propagation_diagnostics)
            .merged(prepared.diagnostics())
            .merged(&supplemental_diagnostics)
            .merged(&literal_diagnostics)
            .merged(&asynchronous_diagnostics),
    )
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{BoundExpressionId, BoundUnit, BoundUnitId, DeclaredValueTypeTemplates};

    use super::check_expression_semantics;
    use crate::CheckerUnitView;
    use crate::test_support::{TestCheckerContext, callable_entry, integer_expression_unit};
    use bray_bound_tree::ExpressionCandidateSet;

    #[test]
    #[should_panic(expected = "Semantic-selection inputs")]
    fn foreign_candidate_expressions_fail_without_partial_results() {
        let (unit, _) = literal_unit(BoundUnitId::new(91));

        let (_, foreign) = literal_unit(BoundUnitId::new(92));

        let declared = DeclaredValueTypeTemplates::new(unit.unit(), unit.key().kind(), [], [], None, None);

        let context = TestCheckerContext::new(false);
        let semantic_context = callable_entry(unit.key());

        let request = CheckerUnitView::new(&unit, &semantic_context, &context);

        check_expression_semantics(
            request,
            &declared,
            &[],
            &[ExpressionCandidateSet::NotApplicable(foreign)],
            &crate::PatternCheckInput::new(),
            &crate::ExpressionTypeInput::new(),
        );
    }

    fn literal_unit(unit: BoundUnitId) -> (BoundUnit, BoundExpressionId) {
        let (unit, expressions) = integer_expression_unit(unit, 1);

        let [expression] = expressions.as_slice() else {
            panic!("literal unit must contain one expression");
        };

        (unit, *expression)
    }
}
