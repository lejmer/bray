use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticCondition, DiagnosticContractObligation,
    DiagnosticContractObligationKind, DiagnosticExecutionProofFailure, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticName, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_syntax::SyntaxKind;

use super::diagnostic::completion_span;
use super::obligations::{TypeRequirementPoint, UnprovenValue};
use crate::portable_condition::portable_condition;
use crate::{CheckerQueryResult, CheckerRequestContext};

/// Creates the errors for what the types of values require and the body that creates or changes them doesn't establish.
pub fn unproven_value_diagnostics<C: CheckerRequestContext + ?Sized>(
    context: &C,
    unproven: &[UnprovenValue],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    unproven_type_requirements(
        context,
        unproven,
        DiagnosticLabelKind::UnprovenTypeRequirement,
        |value| match value {
            UnprovenValue { is_only_reached: true, .. } => DiagnosticNoteKind::ReachedValueRequirement,
            UnprovenValue { trusted: true, .. } => DiagnosticNoteKind::TrustedObligationEvidenceRequired,
            UnprovenValue { .. } => DiagnosticNoteKind::RequirementEvidenceRequired,
        },
    )
}

/// Creates the errors for what a trait requires of every value and the subject type of an implementation doesn't.
pub fn unproven_subject_diagnostics<C: CheckerRequestContext + ?Sized>(
    context: &C,
    unproven: &[UnprovenValue],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    unproven_type_requirements(context, unproven, DiagnosticLabelKind::UnestablishedCondition, |_| {
        DiagnosticNoteKind::RequireConditionOfSubjectType
    })
}

/// Creates one error for each requirement. `label` says what is wrong at the change, and `hint` how to fix it.
fn unproven_type_requirements<C: CheckerRequestContext + ?Sized>(
    context: &C,
    unproven: &[UnprovenValue],
    label: DiagnosticLabelKind,
    hint: impl Fn(&UnprovenValue) -> DiagnosticNoteKind,
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();
    let subject = [Some(DiagnosticName::keyword(SyntaxKind::SelfValueKeyword))];

    for value in unproven {
        let UnprovenValue {
            change,
            required_at,
            declaration,
            condition,
            trusted,
            ..
        } = value;

        let change = change.expect("a requirement of a type is checked at a place in the source");
        let span = completion_span(context, change);

        let condition = condition
            .map(|condition| portable_condition(context, condition, &subject))
            .transpose()?
            .unwrap_or(DiagnosticCondition::Unknown);

        let obligation = DiagnosticContractObligation {
            kind: DiagnosticContractObligationKind::TypeRequirement,
            required: condition.clone(),
            actual: condition,
        };

        let kind = if *trusted {
            DiagnosticKind::CheckingTrustedObligationNotProven
        } else {
            DiagnosticKind::CheckingRequirementNotProven
        };

        let mut diagnostic = Diagnostic::new(DiagnosticId::from_index(diagnostics.len()), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(label, span))
            .with_note(DiagnosticNote::new(hint(value)))
            .with_arg(DiagnosticArg::contract_obligation(obligation))
            .with_arg(DiagnosticArg::execution_proof_failure(
                DiagnosticExecutionProofFailure::Unproven,
            ));

        let required_at = required_at.map(|required_at| match required_at {
            TypeRequirementPoint::Use(source) => (DiagnosticRelatedLocationKind::TypeRequirementUse, source),
            TypeRequirementPoint::Failure(source) => (DiagnosticRelatedLocationKind::TypeRequirementFailure, source),
        });

        if let Some((kind, source)) = required_at {
            let required_at = completion_span(context, source);

            // A use around the change shows nothing that the change doesn't.
            if required_at.source_id() != span.source_id() || !required_at.range().contains_range(span.range()) {
                diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(kind, required_at));
            }
        }

        if let Some(anchor) = context.symbols().declaration_syntax_anchor(*declaration) {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::RequirementOrigin,
                context.source_syntax(anchor).span(),
            ));
        }

        diagnostics.add(diagnostic);
    }

    Ok(diagnostics)
}
