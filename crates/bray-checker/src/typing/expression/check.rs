use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, CheckedExpressionTypes, CheckedLiteralValues, CheckedPatterns,
    CheckedSemanticSelections, DeclaredValueTypeTemplates, ExpressionCandidateSet, SemanticSelection,
    SemanticSelectionEntry,
};
use bray_compiler_known::RepresentationRole;
use bray_symbols::{
    CallableSignatureQuery, GenericConstraintsQuery, GenericTypeConstraintsQuery, StructFieldTypeQuery, TypeId,
    UnionPayloadFieldTypeQuery,
};

use super::built_in_operator;
use super::candidate::{PreparedExpressions, SelectedExpressions, converge, final_selections, prepare_calls};
use super::declared::{PreparedDeclaredTypes, defer_return_operands, prepare_declared_types};
use super::pattern_reference::{
    PreparedPatternReferences, expression_uses_pattern_binding, prepare_pattern_binding_references,
};
use super::variable::{VariableSource, VariableTypes};
use crate::typing::expression::check_literal_values;
use crate::typing::inference::{ExpressionTypeSession, SessionProgress, finish_expression_types_with_deferred};
use crate::typing::pattern::check_source_patterns;
use crate::unit::assert_unit_inputs;
use crate::{
    CheckerOutcome, CheckerQueryError, CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider,
    CheckerUnitView, ExpressionTypeInput, NestedCallableEvidence, PatternCheckInput, PatternSubjectType,
};

/// What every check of a unit or of a part of it needs.
pub struct ExpressionCheckInput {
    declared: PreparedDeclaredTypes,
    declared_patterns: PatternCheckInput,
    expressions: PreparedExpressions,
}

impl ExpressionCheckInput {
    /// Prepares the checks of one unit.
    pub(crate) fn prepare<C>(
        request: CheckerUnitView<'_, C>,
        declared_types: &DeclaredValueTypeTemplates,
        nested_callables: &[NestedCallableEvidence],
        function_types: &[(BoundExpressionId, TypeId)],
        candidate_sets: &[ExpressionCandidateSet],
    ) -> CheckerQueryResult<Self, C::UpstreamError>
    where
        C: CheckerRequestContext
            + CheckerSemanticQueryProvider<GenericConstraintsQuery>
            + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
            + ?Sized,
    {
        assert_unit_inputs(
            request,
            [("declared value types", (declared_types.unit(), declared_types.kind()))],
        );

        let declared = prepare_declared_types(request, declared_types, nested_callables, function_types)?
            .into_value()
            .ok_or(CheckerQueryError::Cancelled)?;

        let expressions = prepare_calls(request, nested_callables, candidate_sets)?
            .into_value()
            .ok_or(CheckerQueryError::Cancelled)?;

        Ok(Self {
            declared,
            declared_patterns: PatternCheckInput::new().with_declared_pattern_types(declared_types),
            expressions,
        })
    }

    /// Checks the patterns that get their values from one source. `selected` holds what the operations of the source
    /// make of its value.
    pub(crate) fn check_variables<C>(
        &self,
        request: CheckerUnitView<'_, C>,
        types: &CheckedExpressionTypes,
        source: &VariableSource,
        selected: Vec<PatternSubjectType>,
    ) -> CheckerQueryResult<CheckedPatterns, C::UpstreamError>
    where
        C: CheckerRequestContext
            + CheckerSemanticQueryProvider<StructFieldTypeQuery>
            + CheckerSemanticQueryProvider<UnionPayloadFieldTypeQuery>
            + ?Sized,
    {
        let input = self
            .declared_patterns
            .declared_types_of(source.patterns().iter().map(|source| source.pattern()))
            .with_subject_types(selected);

        check_source_patterns(request, types, &input, source.patterns())
    }
}

/// Checks the types and the operations of a unit, or of the part of it that `request` is limited to.
pub(crate) fn check_expression_semantics<C>(
    request: CheckerUnitView<'_, C>,
    input: &ExpressionCheckInput,
    variables: &VariableTypes,
    operation_input: &ExpressionTypeInput,
) -> CheckerOutcome<(CheckedExpressionTypes, CheckedSemanticSelections, CheckedLiteralValues), C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let Some(mut session) = ExpressionTypeSession::begin(request, operation_input.operation_selections()).into_value()
    else {
        return CheckerOutcome::Cancelled;
    };

    let references = prepare_pattern_binding_references(request, variables, session.expressions());

    let prepared = match infer_types(request, input, &references, operation_input, &mut session) {
        Ok(SessionProgress::Complete(prepared)) => prepared,
        Ok(SessionProgress::Cancelled) => return CheckerOutcome::Cancelled,
        Err(error) => return CheckerOutcome::from_query_error(error),
    };

    finish_expression_check(request, input, session, prepared, references, operation_input)
}

fn infer_types<'input, C>(
    request: CheckerUnitView<'_, C>,
    input: &'input ExpressionCheckInput,
    references: &PreparedPatternReferences,
    operation_input: &ExpressionTypeInput,
    session: &mut ExpressionTypeSession<'_, C>,
) -> CheckerQueryResult<SessionProgress<SelectedExpressions<'input>>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let mut prepared = input.expressions.select(session.expressions());

    prepared.add_operation_selections(operation_input.operation_selections());

    prepared.defer(
        session
            .expressions()
            .iter()
            .copied()
            .filter(|expression| input.declared.deferred.contains(expression)),
    );

    prepared.defer(references.deferred.iter().copied());

    // Resolved value operations have complete type evidence. A target such as `value.*` and a tuple element have only
    // that and no selection. Keep generic method callees deferred while their call instantiates the member's open
    // signature.
    let resolved = operation_input
        .operation_selections()
        .iter()
        .map(SemanticSelectionEntry::expression)
        .chain(operation_input.evidence().iter().map(|evidence| evidence.expression()));

    for expression in resolved {
        if !request.view().is_callee(expression) {
            prepared.deferred_mut().remove(&expression);
        }
    }

    if input.declared.unsupported_callable_result {
        defer_return_operands(request, session.expressions(), prepared.deferred_mut());
    }

    let declared = input.declared.input.declared_types_of(session.expressions());

    let replaced_evidence = declared
        .evidence()
        .iter()
        .filter_map(|evidence| {
            expression_uses_pattern_binding(request, evidence.expression()).then_some(evidence.expression())
        })
        .collect::<BTreeSet<_>>();

    session.apply_input_replacing_evidence(&declared, &replaced_evidence);
    session.apply_input(operation_input);

    for evidence in &references.evidence {
        session.add_evidence(evidence.expression(), evidence.ty());
    }

    built_in_operator::apply_evidence(request, prepared.built_in_operators(), session);

    if converge(request, &prepared, session)?.is_cancelled() {
        return Ok(SessionProgress::Cancelled);
    }

    let mut converged = session.revision();

    apply_await_completion_evidence(request, session);

    loop {
        if session.apply_next_defaults().is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        if session.revision() == converged {
            break;
        }

        if converge(request, &prepared, session)?.is_cancelled() {
            return Ok(SessionProgress::Cancelled);
        }

        converged = session.revision();
    }

    Ok(SessionProgress::Complete(prepared))
}

fn apply_await_completion_evidence<C>(request: CheckerUnitView<'_, C>, session: &mut ExpressionTypeSession<'_, C>)
where
    C: CheckerRequestContext + ?Sized,
{
    let awaits = session
        .expressions()
        .iter()
        .filter_map(|expression| match request.view().expression(*expression) {
            Some(BoundExpression::Await(awaited)) => Some((*expression, awaited.operand())),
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
    input: &ExpressionCheckInput,
    session: ExpressionTypeSession<'_, C>,
    prepared: SelectedExpressions<'_>,
    references: PreparedPatternReferences,
    operation_input: &ExpressionTypeInput,
) -> CheckerOutcome<(CheckedExpressionTypes, CheckedSemanticSelections, CheckedLiteralValues), C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<CallableSignatureQuery>
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let iteration_sources = operation_input.iteration_sources();
    let operation_selections = operation_input.operation_selections();

    let type_result = match finish_expression_types_with_deferred(
        request,
        session,
        prepared.deferred(),
        &references.deferred,
        &input.declared.byte_arrays,
        operation_selections,
    ) {
        CheckerOutcome::Complete(result) => result,
        CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
        CheckerOutcome::UpstreamFailure(error) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    };

    let (types, mut type_diagnostics) = type_result.into_parts();

    let selected = final_selections(request, &types, &mut type_diagnostics, &references, &prepared);

    let (mut entries, selection_diagnostics) = match selected {
        Ok(Some(result)) => result,
        Ok(None) => return CheckerOutcome::Cancelled,
        Err(error) => return CheckerOutcome::from_query_error(error),
    };

    let (mut propagation_entries, propagation_diagnostics) =
        match crate::typing::selection::select_propagations(request, &types) {
            Ok(Some(result)) => result,
            Ok(None) => return CheckerOutcome::Cancelled,
            Err(error) => return CheckerOutcome::from_query_error(error),
        };

    entries.append(&mut propagation_entries);
    entries.extend(references.selections);

    let operations = operation_selections
        .iter()
        .map(SemanticSelectionEntry::expression)
        .collect::<BTreeSet<_>>();

    entries.retain(|entry| !operations.contains(&entry.expression()));

    // The operations selected since then can give a box the type that its context expects. Discovery then selects its
    // construction again.
    entries.extend(
        operation_selections
            .iter()
            .filter(|entry| {
                let is_box = matches!(
                    request.view().expression(entry.expression()),
                    Some(BoundExpression::BoxConstruction(_))
                );

                let current = types.expression(entry.expression()).map(|ty| ty.ty());

                !is_box || entry.selection().result_type() == current
            })
            .cloned(),
    );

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
            .merged(&input.declared.diagnostics)
            .merged(input.expressions.diagnostics())
            .merged(&references.diagnostics)
            .merged(&literal_diagnostics)
            .merged(&asynchronous_diagnostics),
    )
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{BoundExpressionId, BoundUnit, BoundUnitId, DeclaredValueTypeTemplates};

    use super::ExpressionCheckInput;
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

        let _ = ExpressionCheckInput::prepare(
            request,
            &declared,
            &[],
            &[],
            &[ExpressionCandidateSet::NotApplicable(foreign)],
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
