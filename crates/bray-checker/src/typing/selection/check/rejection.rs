use bray_diagnostics::{
    DiagnosticCallableArgumentRejection, DiagnosticConstructionInputRejection, DiagnosticReceiverCapability,
    DiagnosticReceiverMode, DiagnosticRejectedSelectionCandidate, DiagnosticSelectionRejectionReason,
};

use super::candidate::diagnostic_candidate;
use crate::typing::selection::{
    ReceiverCapability, SelectionCallableArgumentRejection, SelectionCandidateRejectionReason,
    SelectionConstructionInputRejection, SelectionFailure, SelectionFailureCandidate, SelectionRejectedCandidate,
};
use crate::{CheckerRequestContext, CheckerUnitView};

pub(super) fn diagnostic_rejection<C>(
    request: CheckerUnitView<'_, C>,
    rejection: &SelectionRejectedCandidate,
) -> Result<DiagnosticRejectedSelectionCandidate, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let candidate = diagnostic_candidate(request, rejection.candidate())?;
    let reason = diagnostic_rejection_reason(request, rejection.reason())?;

    Ok(DiagnosticRejectedSelectionCandidate::new(candidate, reason))
}

fn diagnostic_rejection_reason<C>(
    request: CheckerUnitView<'_, C>,
    reason: &SelectionCandidateRejectionReason,
) -> Result<DiagnosticSelectionRejectionReason, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let reason = match reason {
        SelectionCandidateRejectionReason::GenericArgumentCount { provided, maximum } => {
            DiagnosticSelectionRejectionReason::GenericArgumentCount { provided: *provided, maximum: *maximum }
        }
        SelectionCandidateRejectionReason::ReceiverPresence { provided, required } => {
            DiagnosticSelectionRejectionReason::ReceiverPresence { provided: *provided, required: *required }
        }
        SelectionCandidateRejectionReason::ReceiverType { provided, required } => {
            DiagnosticSelectionRejectionReason::ReceiverType {
                provided: crate::diagnostic::diagnostic_type(request.context(), *provided)?,
                required: crate::diagnostic::diagnostic_type(request.context(), *required)?,
            }
        }
        SelectionCandidateRejectionReason::ReceiverCapability { provided, required } => {
            DiagnosticSelectionRejectionReason::ReceiverCapability {
                provided: match provided {
                    ReceiverCapability::Shared => DiagnosticReceiverCapability::Shared,
                    ReceiverCapability::Mutable => DiagnosticReceiverCapability::Mutable,
                    ReceiverCapability::Owned => DiagnosticReceiverCapability::Owned,
                    ReceiverCapability::OwnedMutable => DiagnosticReceiverCapability::OwnedMutable,
                },
                required: match required {
                    bray_symbols::ReceiverMode::Shared => DiagnosticReceiverMode::Shared,
                    bray_symbols::ReceiverMode::Mutable => DiagnosticReceiverMode::Mutable,
                    bray_symbols::ReceiverMode::Consuming => DiagnosticReceiverMode::Consuming,
                    bray_symbols::ReceiverMode::ConsumingMutable => DiagnosticReceiverMode::ConsumingMutable,
                },
            }
        }
        SelectionCandidateRejectionReason::CallableArgument(reason) => {
            DiagnosticSelectionRejectionReason::CallableArgument(diagnostic_callable_argument_rejection(
                request, reason,
            )?)
        }
        SelectionCandidateRejectionReason::OperandTypes { provided } => {
            DiagnosticSelectionRejectionReason::OperandTypes {
                provided: provided
                    .iter()
                    .copied()
                    .map(|ty| crate::diagnostic::diagnostic_type(request.context(), ty))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice(),
            }
        }
        SelectionCandidateRejectionReason::ConstructionInput(reason) => {
            DiagnosticSelectionRejectionReason::ConstructionInput(diagnostic_construction_input_rejection(
                request, reason,
            )?)
        }
        SelectionCandidateRejectionReason::PredicateOutsideContract => {
            DiagnosticSelectionRejectionReason::PredicateOutsideContract
        }
        SelectionCandidateRejectionReason::TypeConditionOutsideWith => {
            DiagnosticSelectionRejectionReason::TypeConditionOutsideWith
        }
        SelectionCandidateRejectionReason::ExpressionForm => DiagnosticSelectionRejectionReason::ExpressionForm,
        SelectionCandidateRejectionReason::RequiredImplementation => {
            DiagnosticSelectionRejectionReason::RequiredImplementation
        }
        SelectionCandidateRejectionReason::RequiredLanguageOperation => {
            DiagnosticSelectionRejectionReason::RequiredLanguageOperation
        }
    };

    Ok(reason)
}

fn diagnostic_callable_argument_rejection<C>(
    request: CheckerUnitView<'_, C>,
    reason: &SelectionCallableArgumentRejection,
) -> Result<DiagnosticCallableArgumentRejection, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let reason = match reason {
        SelectionCallableArgumentRejection::PositionalAfterNamed { ordinal } => {
            DiagnosticCallableArgumentRejection::PositionalAfterNamed { ordinal: *ordinal }
        }
        SelectionCallableArgumentRejection::UnknownName { provided, accepted } => {
            DiagnosticCallableArgumentRejection::UnknownName {
                provided: provided.clone(),
                accepted: accepted.iter().cloned().collect(),
            }
        }
        SelectionCallableArgumentRejection::PositionalUnavailable { ordinal } => {
            DiagnosticCallableArgumentRejection::PositionalUnavailable { ordinal: *ordinal }
        }
        SelectionCallableArgumentRejection::Duplicate { name, ordinal } => {
            DiagnosticCallableArgumentRejection::Duplicate { name: name.clone(), ordinal: *ordinal }
        }
        SelectionCallableArgumentRejection::Type { name, ordinal, expected, actual } => {
            DiagnosticCallableArgumentRejection::Type {
                name: name.clone(),
                ordinal: *ordinal,
                expected: crate::diagnostic::diagnostic_type(request.context(), *expected)?,
                actual: crate::diagnostic::diagnostic_type(request.context(), *actual)?,
            }
        }
        SelectionCallableArgumentRejection::Missing { name, ordinal, expected } => {
            DiagnosticCallableArgumentRejection::Missing {
                name: name.clone(),
                ordinal: *ordinal,
                expected: crate::diagnostic::diagnostic_type(request.context(), *expected)?,
            }
        }
    };

    Ok(reason)
}

fn diagnostic_construction_input_rejection<C>(
    request: CheckerUnitView<'_, C>,
    reason: &SelectionConstructionInputRejection,
) -> Result<DiagnosticConstructionInputRejection, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let reason = match reason {
        SelectionConstructionInputRejection::PositionalAfterNamed => {
            DiagnosticConstructionInputRejection::PositionalAfterNamed
        }
        SelectionConstructionInputRejection::UnknownName { provided, accepted } => {
            DiagnosticConstructionInputRejection::UnknownName {
                provided: provided.clone(),
                accepted: accepted.iter().cloned().collect(),
            }
        }
        SelectionConstructionInputRejection::PositionalUnavailable { ordinal } => {
            DiagnosticConstructionInputRejection::PositionalUnavailable { ordinal: *ordinal }
        }
        SelectionConstructionInputRejection::Duplicate { name, ordinal } => {
            DiagnosticConstructionInputRejection::Duplicate { name: name.clone(), ordinal: *ordinal }
        }
        SelectionConstructionInputRejection::Type { name, ordinal, expected, actual } => {
            DiagnosticConstructionInputRejection::Type {
                name: name.clone(),
                ordinal: *ordinal,
                expected: crate::diagnostic::diagnostic_type(request.context(), *expected)?,
                actual: crate::diagnostic::diagnostic_type(request.context(), *actual)?,
            }
        }
        SelectionConstructionInputRejection::Missing { name, ordinal, expected } => {
            DiagnosticConstructionInputRejection::Missing {
                name: name.clone(),
                ordinal: *ordinal,
                expected: crate::diagnostic::diagnostic_type(request.context(), *expected)?,
            }
        }
    };

    Ok(reason)
}

pub(super) fn failure_candidates(failure: &SelectionFailure) -> Option<&[SelectionFailureCandidate]> {
    match failure {
        SelectionFailure::Ambiguous(candidates) | SelectionFailure::Inaccessible { candidates, .. } => Some(candidates),
        SelectionFailure::Unavailable | SelectionFailure::Incompatible(_) | SelectionFailure::Recovered => None,
    }
}
