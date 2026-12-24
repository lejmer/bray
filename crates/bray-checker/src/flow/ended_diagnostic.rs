use std::collections::{BTreeMap, BTreeSet};

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticContractObligation, DiagnosticContractObligationKind,
    DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName, DiagnosticNote, DiagnosticNoteKind,
    DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::ConstantTermId;

use super::diagnostic::{completion_span, with_evidence_ends};
use super::unproven::{EndedRequirement, RequirementPoint};
use crate::portable_condition;
use crate::{CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

/// Creates the errors for the trusted conditions that the declaration of a body requires and that the body ends without
/// saying so. `inputs` names the inputs of the body, and `clauses` has each requirement with the place that states it,
/// when the source of the declaration tells.
pub fn ended_requirement_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ended: &[EndedRequirement],
    inputs: &[Option<DiagnosticName>],
    clauses: &[(ConstantTermId, Option<SourceSpan>)],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut found = BTreeMap::<_, (BTreeSet<_>, _)>::new();

    for EndedRequirement { clause, at, evidence_ends } in ended {
        let at = at.expect("only a body that has source states requirements");

        let (ends, first) = found.entry(*clause).or_insert_with(|| (BTreeSet::new(), at));

        ends.extend(evidence_ends.iter().copied());

        // A failure only matters when the condition holds wherever the body completes.
        if matches!(at, RequirementPoint::Use(_)) {
            *first = at;
        }
    }

    let mut diagnostics = DiagnosticBag::new();

    for (clause, (mut ends, at)) in found {
        let (condition, stated) = clauses[clause];

        let condition = portable_condition(request.context(), condition, inputs)?;
        let span = completion_span(request.context(), ends.pop_first().unwrap_or(at.source()));

        let diagnostic = Diagnostic::new(DiagnosticKind::CheckingEndedRequirementNotStated, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::RequirementEnd, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::StateEndOfRequirement))
            .with_arg(DiagnosticArg::contract_obligation(DiagnosticContractObligation {
                kind: DiagnosticContractObligationKind::OwnRequirement,
                required: condition.clone(),
                actual: condition,
            }));

        let mut diagnostic = with_evidence_ends(request, diagnostic, &ends);

        if let RequirementPoint::Failure(source) = at {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::RequirementFailure,
                completion_span(request.context(), source),
            ));
        }

        diagnostics.add(match stated {
            Some(stated) => diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::RequirementOrigin,
                stated,
            )),
            None => diagnostic,
        });
    }

    Ok(diagnostics)
}
