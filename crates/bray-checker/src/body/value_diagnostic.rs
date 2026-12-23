use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticCondition, DiagnosticContractObligation,
    DiagnosticContractObligationKind, DiagnosticExecutionProofFailure, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticName, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_syntax::SyntaxKind;

use super::obligations::UnprovenValue;
use crate::portable_condition::portable_condition;
use crate::{CheckerQueryResult, CheckerRequestContext};

/// Creates the errors for what the types of values require and the body that creates or changes them doesn't establish.
pub fn unproven_value_diagnostics<C: CheckerRequestContext + ?Sized>(
    context: &C,
    unproven: &[UnprovenValue],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    unproven_type_requirements(context, unproven, |value| match value {
        UnprovenValue { is_only_reached: true, .. } => DiagnosticNoteKind::ReachedValueRequirement,
        UnprovenValue { trusted: true, .. } => DiagnosticNoteKind::TrustedObligationEvidenceRequired,
        UnprovenValue { .. } => DiagnosticNoteKind::RequirementEvidenceRequired,
    })
}

/// Creates the errors for what a trait requires of every value and the subject type of an implementation doesn't.
pub fn unproven_subject_diagnostics<C: CheckerRequestContext + ?Sized>(
    context: &C,
    unproven: &[UnprovenValue],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    unproven_type_requirements(context, unproven, |_| DiagnosticNoteKind::RequireConditionOfSubjectType)
}

/// Creates one error for each requirement. `hint` says how to fix one.
fn unproven_type_requirements<C: CheckerRequestContext + ?Sized>(
    context: &C,
    unproven: &[UnprovenValue],
    hint: impl Fn(&UnprovenValue) -> DiagnosticNoteKind,
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();
    let subject = [Some(DiagnosticName::keyword(SyntaxKind::SelfValueKeyword))];

    for value in unproven {
        let UnprovenValue { source, declaration, condition, trusted, .. } = value;
        let source = source.expect("a requirement of a type is checked at a place in the source");
        let span = context.source(source).span();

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
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, span))
            .with_note(DiagnosticNote::new(hint(value)))
            .with_arg(DiagnosticArg::contract_obligation(obligation))
            .with_arg(DiagnosticArg::execution_proof_failure(
                DiagnosticExecutionProofFailure::Unproven,
            ));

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
