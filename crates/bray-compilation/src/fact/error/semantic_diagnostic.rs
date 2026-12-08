use bray_diagnostics::{
    DiagnosticFailureFact, DiagnosticFailureField, DiagnosticSemanticQueryFailure, DiagnosticSemanticQueryReason,
};

use super::diagnostic_context::{count_field, identity_field, key_field, natural_field};
use super::semantic_context::semantic_query_context;
use crate::compilation::{SemanticDataKind, SemanticQueryError, SemanticQueryFailure};

pub(crate) fn diagnostic_semantic_query_failure(error: &SemanticQueryError) -> DiagnosticSemanticQueryFailure {
    match error.cause() {
        SemanticQueryFailure::Contract(failure) => {
            let mut context = semantic_query_context(failure.context());

            let data = semantic_data_kind(failure.data());

            context.push(key_field("data", data.as_str()));

            DiagnosticSemanticQueryFailure::new(DiagnosticSemanticQueryReason::CapacityExceeded(data), context)
                .with_facts([DiagnosticFailureFact::ActualValue(failure.value())])
        }
        SemanticQueryFailure::GenericSubstitution { owner, .. } => DiagnosticSemanticQueryFailure::new(
            DiagnosticSemanticQueryReason::GenericSubstitutionOrdinalOverflow,
            owner.iter().map(|owner| identity_field("owner", owner)).collect::<Vec<_>>(),
        ),
    }
}

pub(crate) fn push_generic_substitution_failure(
    context: &mut Vec<DiagnosticFailureField>,
    cause: &bray_symbols::GenericSubstitutionShapeError,
) {
    use bray_symbols::GenericSubstitutionShapeError as Error;

    match cause {
        Error::ArgumentCountMismatch { parameter_count, argument_count } => {
            context.push(natural_field("parameter_count", *parameter_count));
            context.push(natural_field("argument_count", *argument_count));
        }
        Error::ArgumentKindMismatch { ordinal, expected, actual } => {
            context.push(count_field("ordinal", u64::from(*ordinal)));
            context.push(key_field("expected", generic_argument_kind(*expected)));
            context.push(key_field("actual", generic_argument_kind(*actual)));
        }
        Error::OrdinalOverflow => {}
    }
}

pub(crate) fn push_semantic_value_failure(
    context: &mut Vec<DiagnosticFailureField>,
    cause: bray_symbols::SemanticValueStoreError,
) {
    use bray_diagnostics::DiagnosticSemanticValueFailure as Failure;

    match crate::fact::diagnostic_semantic_value_failure(cause) {
        Failure::CapacityExhausted { kind } => context.push(key_field("value_kind", kind)),
    }
}

pub(crate) const fn generic_substitution_reason(cause: &bray_symbols::GenericSubstitutionShapeError) -> &'static str {
    use bray_symbols::GenericSubstitutionShapeError as Error;

    match cause {
        Error::ArgumentCountMismatch { .. } => "generic_substitution_argument_count_mismatch",
        Error::ArgumentKindMismatch { .. } => "generic_substitution_argument_kind_mismatch",
        Error::OrdinalOverflow => "generic_substitution_ordinal_overflow",
    }
}

const fn generic_argument_kind(kind: bray_symbols::GenericArgumentKind) -> &'static str {
    kind.as_str()
}

const fn semantic_data_kind(kind: SemanticDataKind) -> bray_diagnostics::DiagnosticSemanticData {
    use bray_diagnostics::DiagnosticSemanticData as Data;

    match kind {
        SemanticDataKind::BoundExpression => Data::BoundExpression,
        SemanticDataKind::BoundUnit => Data::BoundUnit,
        SemanticDataKind::CallableSignature => Data::CallableSignature,
        SemanticDataKind::ConstantDefinition => Data::ConstantDefinition,
        SemanticDataKind::ConstantTerm => Data::ConstantTerm,
        SemanticDataKind::DeclarationRecord => Data::DeclarationRecord,
        SemanticDataKind::ExecutionEvidence => Data::ExecutionEvidence,
        SemanticDataKind::GenericConstraint => Data::GenericConstraint,
        SemanticDataKind::GenericSubstitution => Data::GenericSubstitution,
        SemanticDataKind::Implementation => Data::Implementation,
        SemanticDataKind::ImplementationCandidate => Data::ImplementationCandidate,
        SemanticDataKind::ImplementationComparison => Data::ImplementationComparison,
        SemanticDataKind::ImplementationUsing => Data::ImplementationUsing,
        SemanticDataKind::ImportedTemplate => Data::ImportedTemplate,
        SemanticDataKind::IterationProtocol => Data::IterationProtocol,
        SemanticDataKind::IterationSource => Data::IterationSource,
        SemanticDataKind::LiteralValue => Data::LiteralValue,
        SemanticDataKind::MemberName => Data::MemberName,
        SemanticDataKind::OperationSelection => Data::OperationSelection,
        SemanticDataKind::OverloadComparison => Data::OverloadComparison,
        SemanticDataKind::RuntimeDefault => Data::RuntimeDefault,
        SemanticDataKind::SourceAnchor => Data::SourceAnchor,
        SemanticDataKind::SourceSnapshot => Data::SourceSnapshot,
        SemanticDataKind::Symbol => Data::Symbol,
        SemanticDataKind::SymbolKey => Data::SymbolKey,
        SemanticDataKind::SymbolQuery(_) => Data::SymbolQuery,
        SemanticDataKind::Syntax => Data::Syntax,
        SemanticDataKind::ContainingModule => Data::ContainingModule,
        SemanticDataKind::TraitApplication => Data::TraitApplication,
        SemanticDataKind::Type => Data::Type,
        SemanticDataKind::LifecycleMember => Data::LifecycleMember,
        SemanticDataKind::TypeSurface => Data::TypeSurface,
        SemanticDataKind::Diagnostic => Data::Diagnostic,
    }
}
