use bray_bound_tree::{
    BoundExpressionId, BoundReferenceTarget, BoundSourceAnchor, CheckedSemanticSelections, SemanticSelection,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticCondition, DiagnosticContractObligation,
    DiagnosticContractObligationKind, DiagnosticExecutionProofFailure, DiagnosticExpressionCategory, DiagnosticId,
    DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName, DiagnosticNote, DiagnosticNoteKind,
    DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_symbols::AnySymbolId;

use super::obligations::UnprovenRequirement;
use crate::analysis::condition_over;
use crate::diagnostic::{expression_category, expression_snippet};
use crate::{CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

/// Creates the errors for the requirements of calls that a body doesn't establish. `compile_time` says whether the body
/// is evaluated at compile time, where no requirement can be checked instead.
pub fn unproven_requirement_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    unproven: &[UnprovenRequirement],
    compile_time: bool,
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for requirement in unproven {
        let source = requirement
            .source
            .unwrap_or_else(|| panic!("{:?} calls from a body that has source", requirement.operation));

        let span = request.source(source).span();
        let invocation = invocation(request, selections, source);

        let (required, actual) = inputs(request, invocation.map(|(_, selection)| selection))?;

        let obligation = DiagnosticContractObligation {
            kind: if requirement.cleanup {
                DiagnosticContractObligationKind::CleanupRequirement
            } else {
                DiagnosticContractObligationKind::CallRequirement
            },
            required: condition_over(request.context(), requirement.condition, &required)?,
            actual: condition_over(request.context(), requirement.condition, &actual)?,
        };

        let category = invocation.map_or(DiagnosticExpressionCategory::ControlFlow, |(expression, _)| {
            expression_category(
                request
                    .view()
                    .expression(expression)
                    .expect("a selected call belongs to its body"),
            )
        });

        let note = if compile_time {
            DiagnosticNoteKind::CompileTimeRequirementEvidenceRequired
        } else {
            DiagnosticNoteKind::RequirementEvidenceRequired
        };

        let mut diagnostic = Diagnostic::new(
            DiagnosticId::from_index(diagnostics.len()),
            DiagnosticKind::CheckingRequirementNotProven,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_arg(DiagnosticArg::expression_category(category))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, span))
        .with_note(DiagnosticNote::new(note))
        .with_arg(DiagnosticArg::contract_obligation(obligation))
        .with_arg(DiagnosticArg::execution_proof_failure(
            DiagnosticExecutionProofFailure::Unproven,
        ));

        if let Some(callable) = requirement.callable {
            let callable = callable.definition().symbol();

            if let Some(name) = request.member_name(callable)? {
                diagnostic = diagnostic.with_label(
                    DiagnosticLabel::secondary(DiagnosticLabelKind::RequiringCallable, span)
                        .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&name))),
                );
            }

            if let Some(anchor) = request.symbols().declaration_syntax_anchor(callable) {
                diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                    DiagnosticRelatedLocationKind::RequirementOrigin,
                    request.source_syntax(anchor).span(),
                ));
            }
        }

        diagnostics.add(diagnostic);
    }

    Ok(diagnostics)
}

/// Returns the expression that makes a call, and what it selected.
fn invocation<'a, C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selections: &'a CheckedSemanticSelections,
    source: BoundSourceAnchor,
) -> Option<(BoundExpressionId, &'a SemanticSelection)> {
    request
        .unit()
        .tree()
        .expressions()
        .filter(|(_, expression)| expression.origin().source_anchor() == source)
        .find_map(|(id, _)| Some((id, selections.expression(id)?)))
}

type Inputs = Vec<DiagnosticCondition>;

/// Returns how the inputs of a call are shown as the callee declares them and as the caller supplies them.
fn inputs<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    selection: Option<&SemanticSelection>,
) -> CheckerQueryResult<(Inputs, Inputs), C::UpstreamError> {
    let mut inputs = Vec::new();

    for input in selection.into_iter().flat_map(SemanticSelection::inputs) {
        let Some(ordinal) = selection.and_then(|selection| selection.input_ordinal(input.root())) else {
            continue;
        };

        let declared = match input.reference() {
            Some(BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(_))) => {
                Some(DiagnosticName::keyword(bray_syntax::SyntaxKind::SelfValueKeyword))
            }
            Some(BoundReferenceTarget::Surface(symbol)) => {
                request.member_name(symbol)?.as_ref().map(DiagnosticName::of)
            }
            _ => None,
        };

        let declared = declared.map_or(DiagnosticCondition::Argument(ordinal.raw()), |name| {
            DiagnosticCondition::Named(vec![name])
        });

        // The callee evaluates a default itself, so only its name is known.
        let supplied = match input.expression() {
            Some(expression) => DiagnosticCondition::Source(expression_snippet(request, expression)),
            None => declared.clone(),
        };

        inputs.push((ordinal, declared, supplied));
    }

    inputs.sort_unstable_by_key(|(ordinal, _, _)| *ordinal);

    Ok(inputs.into_iter().map(|(_, declared, supplied)| (declared, supplied)).unzip())
}
