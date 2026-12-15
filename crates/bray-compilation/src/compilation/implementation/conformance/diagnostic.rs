use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticCallableBehaviorComponent, DiagnosticCallableBehaviorPhase,
    DiagnosticCallableContractClauseCategory, DiagnosticCallableContractMismatch, DiagnosticCallableContractSurface,
    DiagnosticConstraintCategory, DiagnosticGenericConstraintMismatch, DiagnosticGenericParameterCategory,
    DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticReceiverMode,
    DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, DiagnosticTraitFulfillmentMismatch, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    ImplementationSymbolId, TypeExpressionTemplate, diagnostic_callable_abi, diagnostic_callable_constness,
    diagnostic_callable_execution, diagnostic_callable_parameter_mode, diagnostic_callable_position,
    diagnostic_callable_trust,
};

use super::compatibility::{
    CallableBehaviorComponent, CallableBehaviorPhase, CallableContractClauseCategory, CallableContractMismatch,
    CallableContractSurface, ConstraintCategory, GenericConstraintMismatch, GenericParameterCategory,
    GenericSurfaceMismatch, TraitFulfillmentMismatch,
};
use super::member::MemberSlot;
use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(super) fn diagnostic_trait_mismatch(
        &self,
        implementation: ImplementationSymbolId,
        mismatch: TraitFulfillmentMismatch,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticTraitFulfillmentMismatch, FactQueryError> {
        let diagnostic_count = |value| diagnostic_count(implementation, value);

        let type_value = |template: &TypeExpressionTemplate| {
            crate::compilation::foreign::diagnostic::template_diagnostic_type(self, template, cancellation)
        };

        let mismatch = match mismatch {
            TraitFulfillmentMismatch::MemberCategory => DiagnosticTraitFulfillmentMismatch::MemberCategory,
            TraitFulfillmentMismatch::Generic(mismatch) => match mismatch {
                GenericSurfaceMismatch::FulfillmentIsNotGeneric => {
                    DiagnosticTraitFulfillmentMismatch::FulfillmentIsNotGeneric
                }
                GenericSurfaceMismatch::ParameterCount { required, provided } => {
                    DiagnosticTraitFulfillmentMismatch::GenericParameterCount {
                        required: diagnostic_count(required)?,
                        provided: diagnostic_count(provided)?,
                    }
                }
                GenericSurfaceMismatch::ParameterCategory { ordinal, required, provided } => {
                    DiagnosticTraitFulfillmentMismatch::GenericParameterCategory {
                        ordinal: diagnostic_count(ordinal)?,
                        required: diagnostic_generic_category(required),
                        provided: diagnostic_generic_category(provided),
                    }
                }
                GenericSurfaceMismatch::ConstantParameterType { ordinal, required, provided } => {
                    DiagnosticTraitFulfillmentMismatch::GenericConstantParameterType {
                        ordinal: diagnostic_count(ordinal)?,
                        required: type_value(&required)?,
                        provided: type_value(&provided)?,
                    }
                }
                GenericSurfaceMismatch::Constraints(mismatch) => {
                    DiagnosticTraitFulfillmentMismatch::GenericConstraints(diagnostic_generic_constraint_mismatch(
                        implementation,
                        mismatch,
                    )?)
                }
            },
            TraitFulfillmentMismatch::Receiver { required, provided } => DiagnosticTraitFulfillmentMismatch::Receiver {
                required: required.map(diagnostic_receiver_mode),
                provided: provided.map(diagnostic_receiver_mode),
            },
            TraitFulfillmentMismatch::CallableConstness { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableConstness {
                    required: diagnostic_callable_constness(required),
                    provided: diagnostic_callable_constness(provided),
                }
            }
            TraitFulfillmentMismatch::CallableExecution { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableExecution {
                    required: diagnostic_callable_execution(required),
                    provided: diagnostic_callable_execution(provided),
                }
            }
            TraitFulfillmentMismatch::CallableTrust { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableTrust {
                    required: diagnostic_callable_trust(required),
                    provided: diagnostic_callable_trust(provided),
                }
            }
            TraitFulfillmentMismatch::CallableAbi { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableAbi {
                    required: diagnostic_callable_abi(required),
                    provided: diagnostic_callable_abi(provided),
                }
            }
            TraitFulfillmentMismatch::CallableParameterCount { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableParameterCount {
                    required: diagnostic_count(required)?,
                    provided: diagnostic_count(provided)?,
                }
            }
            TraitFulfillmentMismatch::CallableParameterName { ordinal, required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableParameterName {
                    ordinal: diagnostic_count(ordinal)?,
                    required: required.clone(),
                    provided: provided.clone(),
                }
            }
            TraitFulfillmentMismatch::CallableParameterPosition { ordinal, required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableParameterPosition {
                    ordinal: diagnostic_count(ordinal)?,
                    required: diagnostic_callable_position(required),
                    provided: diagnostic_callable_position(provided),
                }
            }
            TraitFulfillmentMismatch::CallableParameterMode { ordinal, required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableParameterMode {
                    ordinal: diagnostic_count(ordinal)?,
                    required: diagnostic_callable_parameter_mode(required),
                    provided: diagnostic_callable_parameter_mode(provided),
                }
            }
            TraitFulfillmentMismatch::CallableParameterType { ordinal, required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableParameterType {
                    ordinal: diagnostic_count(ordinal)?,
                    required: type_value(&required)?,
                    provided: type_value(&provided)?,
                }
            }
            TraitFulfillmentMismatch::CallableResultType { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableResultType {
                    required: type_value(&required)?,
                    provided: type_value(&provided)?,
                }
            }
            TraitFulfillmentMismatch::CallableParameterDefault { ordinal, required, provided } => {
                DiagnosticTraitFulfillmentMismatch::CallableParameterDefault {
                    ordinal: diagnostic_count(ordinal)?,
                    required,
                    provided,
                }
            }
            TraitFulfillmentMismatch::CallableContract(mismatch) => {
                DiagnosticTraitFulfillmentMismatch::CallableContract(diagnostic_callable_contract_mismatch(
                    implementation,
                    mismatch,
                )?)
            }
            TraitFulfillmentMismatch::ConstantType { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::ConstantType {
                    required: type_value(&required)?,
                    provided: type_value(&provided)?,
                }
            }
            TraitFulfillmentMismatch::TypeValueUnavailable => DiagnosticTraitFulfillmentMismatch::TypeValueUnavailable,
            TraitFulfillmentMismatch::PredicateTrust { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::PredicateTrust { required, provided }
            }
            TraitFulfillmentMismatch::PredicateParameterCount { required, provided } => {
                DiagnosticTraitFulfillmentMismatch::PredicateParameterCount {
                    required: diagnostic_count(required)?,
                    provided: diagnostic_count(provided)?,
                }
            }
            TraitFulfillmentMismatch::PredicateParameterName { ordinal, required, provided } => {
                DiagnosticTraitFulfillmentMismatch::PredicateParameterName {
                    ordinal: diagnostic_count(ordinal)?,
                    required: required.clone(),
                    provided: provided.clone(),
                }
            }
            TraitFulfillmentMismatch::PredicateParameterType { ordinal, required, provided } => {
                DiagnosticTraitFulfillmentMismatch::PredicateParameterType {
                    ordinal: diagnostic_count(ordinal)?,
                    required: type_value(&required)?,
                    provided: type_value(&provided)?,
                }
            }
        };

        Ok(mismatch)
    }
}

fn diagnostic_count(implementation: ImplementationSymbolId, value: usize) -> Result<u64, FactQueryError> {
    u64::try_from(value).map_err(|_| {
        crate::compilation::SemanticQueryFailure::contract(
            crate::compilation::SemanticQueryContext::Symbol(implementation.into_any()),
            crate::compilation::SemanticQueryViolation::CapacityExceeded {
                data: crate::compilation::SemanticDataKind::Diagnostic,
                value,
            },
        )
        .into()
    })
}

fn diagnostic_generic_constraint_mismatch(
    implementation: ImplementationSymbolId,
    mismatch: GenericConstraintMismatch,
) -> Result<DiagnosticGenericConstraintMismatch, FactQueryError> {
    let diagnostic_count = |value| diagnostic_count(implementation, value);

    let mismatch = match mismatch {
        GenericConstraintMismatch::Count { required, provided } => DiagnosticGenericConstraintMismatch::Count {
            required: diagnostic_count(required)?,
            provided: diagnostic_count(provided)?,
        },
        GenericConstraintMismatch::Ordinal { index } => {
            DiagnosticGenericConstraintMismatch::Ordinal(diagnostic_count(index)?)
        }
        GenericConstraintMismatch::Category { index, required, provided } => {
            DiagnosticGenericConstraintMismatch::Category {
                index: diagnostic_count(index)?,
                required: diagnostic_constraint_category(required),
                provided: diagnostic_constraint_category(provided),
            }
        }
        GenericConstraintMismatch::PredicateDependencies { index } => {
            DiagnosticGenericConstraintMismatch::PredicateDependencies(diagnostic_count(index)?)
        }
        GenericConstraintMismatch::TraitSatisfaction { index } => {
            DiagnosticGenericConstraintMismatch::TraitSatisfaction(diagnostic_count(index)?)
        }
        GenericConstraintMismatch::TypeEquality { index } => {
            DiagnosticGenericConstraintMismatch::TypeEquality(diagnostic_count(index)?)
        }
        GenericConstraintMismatch::Condition { index } => {
            DiagnosticGenericConstraintMismatch::Condition(diagnostic_count(index)?)
        }
    };

    Ok(mismatch)
}

fn diagnostic_callable_contract_mismatch(
    implementation: ImplementationSymbolId,
    mismatch: CallableContractMismatch,
) -> Result<DiagnosticCallableContractMismatch, FactQueryError> {
    let diagnostic_count = |value| diagnostic_count(implementation, value);

    let mismatch = match mismatch {
        CallableContractMismatch::ClauseCount { surface, required, provided } => {
            DiagnosticCallableContractMismatch::ClauseCount {
                surface: diagnostic_callable_contract_surface(surface),
                required: diagnostic_count(required)?,
                provided: diagnostic_count(provided)?,
            }
        }
        CallableContractMismatch::ClauseOrdinal { surface, index } => {
            DiagnosticCallableContractMismatch::ClauseOrdinal {
                surface: diagnostic_callable_contract_surface(surface),
                index: diagnostic_count(index)?,
            }
        }
        CallableContractMismatch::ClauseKind { surface, index } => DiagnosticCallableContractMismatch::ClauseKind {
            surface: diagnostic_callable_contract_surface(surface),
            index: diagnostic_count(index)?,
        },
        CallableContractMismatch::ClauseCategory { surface, index, required, provided } => {
            DiagnosticCallableContractMismatch::ClauseCategory {
                surface: diagnostic_callable_contract_surface(surface),
                index: diagnostic_count(index)?,
                required: diagnostic_callable_clause_category(required),
                provided: diagnostic_callable_clause_category(provided),
            }
        }
        CallableContractMismatch::PredicateDependencies { surface, index } => {
            DiagnosticCallableContractMismatch::PredicateDependencies {
                surface: diagnostic_callable_contract_surface(surface),
                index: diagnostic_count(index)?,
            }
        }
        CallableContractMismatch::PredicateCondition { surface, index } => {
            DiagnosticCallableContractMismatch::PredicateCondition {
                surface: diagnostic_callable_contract_surface(surface),
                index: diagnostic_count(index)?,
            }
        }
        CallableContractMismatch::TraitSatisfaction { surface, index } => {
            DiagnosticCallableContractMismatch::TraitSatisfaction {
                surface: diagnostic_callable_contract_surface(surface),
                index: diagnostic_count(index)?,
            }
        }
        CallableContractMismatch::Behavior { phase, component } => DiagnosticCallableContractMismatch::Behavior {
            phase: diagnostic_callable_behavior_phase(phase),
            component: diagnostic_callable_behavior_component(component),
        },
        CallableContractMismatch::DeferredExecutionPresence => {
            DiagnosticCallableContractMismatch::DeferredExecutionPresence
        }
    };

    Ok(mismatch)
}

const fn diagnostic_constraint_category(value: ConstraintCategory) -> DiagnosticConstraintCategory {
    match value {
        ConstraintCategory::Predicate => DiagnosticConstraintCategory::Predicate,
        ConstraintCategory::TraitSatisfaction => DiagnosticConstraintCategory::TraitSatisfaction,
        ConstraintCategory::TypeEquality => DiagnosticConstraintCategory::TypeEquality,
        ConstraintCategory::Condition => DiagnosticConstraintCategory::Condition,
    }
}

const fn diagnostic_callable_clause_category(
    value: CallableContractClauseCategory,
) -> DiagnosticCallableContractClauseCategory {
    match value {
        CallableContractClauseCategory::Predicate => DiagnosticCallableContractClauseCategory::Predicate,
        CallableContractClauseCategory::TraitSatisfaction => {
            DiagnosticCallableContractClauseCategory::TraitSatisfaction
        }
    }
}

const fn diagnostic_callable_behavior_phase(value: CallableBehaviorPhase) -> DiagnosticCallableBehaviorPhase {
    match value {
        CallableBehaviorPhase::Invocation => DiagnosticCallableBehaviorPhase::Invocation,
        CallableBehaviorPhase::DeferredExecution => DiagnosticCallableBehaviorPhase::DeferredExecution,
    }
}

const fn diagnostic_callable_behavior_component(
    value: CallableBehaviorComponent,
) -> DiagnosticCallableBehaviorComponent {
    match value {
        CallableBehaviorComponent::Effects => DiagnosticCallableBehaviorComponent::Effects,
        CallableBehaviorComponent::Capabilities => DiagnosticCallableBehaviorComponent::Capabilities,
        CallableBehaviorComponent::TrustedCapabilities => DiagnosticCallableBehaviorComponent::TrustedCapabilities,
        CallableBehaviorComponent::ExecutionRequirements => DiagnosticCallableBehaviorComponent::ExecutionRequirements,
        CallableBehaviorComponent::LifecycleObligations => DiagnosticCallableBehaviorComponent::LifecycleObligations,
        CallableBehaviorComponent::Dependencies => DiagnosticCallableBehaviorComponent::Dependencies,
    }
}

const fn diagnostic_generic_category(category: GenericParameterCategory) -> DiagnosticGenericParameterCategory {
    match category {
        GenericParameterCategory::Type => DiagnosticGenericParameterCategory::Type,
        GenericParameterCategory::Constant => DiagnosticGenericParameterCategory::Constant,
    }
}

const fn diagnostic_receiver_mode(mode: bray_symbols::ReceiverMode) -> DiagnosticReceiverMode {
    match mode {
        bray_symbols::ReceiverMode::Shared => DiagnosticReceiverMode::Shared,
        bray_symbols::ReceiverMode::Mutable => DiagnosticReceiverMode::Mutable,
        bray_symbols::ReceiverMode::Consuming => DiagnosticReceiverMode::Consuming,
        bray_symbols::ReceiverMode::ConsumingMutable => DiagnosticReceiverMode::ConsumingMutable,
    }
}

const fn diagnostic_callable_contract_surface(value: CallableContractSurface) -> DiagnosticCallableContractSurface {
    match value {
        CallableContractSurface::InvocationPreconditions => DiagnosticCallableContractSurface::InvocationPreconditions,
        CallableContractSurface::StaticConstraints => DiagnosticCallableContractSurface::StaticConstraints,
        CallableContractSurface::CompletionPostconditions => {
            DiagnosticCallableContractSurface::CompletionPostconditions
        }
    }
}

pub(super) fn conformance_diagnostic(
    symbols: &bray_symbols::SymbolGraph,
    kind: DiagnosticKind,
    span_symbol: bray_symbols::AnySymbolId,
    slot: &MemberSlot,
    mismatch: Option<DiagnosticTraitFulfillmentMismatch>,
    related: impl IntoIterator<Item = (DiagnosticRelatedLocationKind, bray_symbols::AnySymbolId)>,
) -> Result<Diagnostic, FactQueryError> {
    let anchor = symbols.declaration_syntax_anchor(span_symbol).ok_or_else(|| {
        crate::compilation::SemanticQueryFailure::contract(
            crate::compilation::SemanticQueryContext::Symbol(span_symbol),
            crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::SourceAnchor),
        )
    })?;

    let member = match slot {
        MemberSlot::Named(_, name) => DiagnosticArg::trait_member_name(bray_diagnostics::DiagnosticName::of(&name)),
        MemberSlot::Constructor => DiagnosticArg::trait_member_kind(bray_syntax::SyntaxKind::ConstructKeyword),
        MemberSlot::Finalizer => DiagnosticArg::trait_member_kind(bray_syntax::SyntaxKind::FinalizeKeyword),
        MemberSlot::Destructor => DiagnosticArg::trait_member_kind(bray_syntax::SyntaxKind::DestructKeyword),
        MemberSlot::ScopeEnter => DiagnosticArg::trait_member_kind(bray_syntax::SyntaxKind::EnterKeyword),
        MemberSlot::ScopeExit => DiagnosticArg::trait_member_kind(bray_syntax::SyntaxKind::ExitKeyword),
    };

    let primary_span = SourceSpan::new(anchor.source_id(), anchor.range());

    let mut diagnostic = Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
        .with_primary_span(primary_span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::TraitFulfillment, primary_span))
        .with_arg(member)
        .with_optional_arg(mismatch.map(DiagnosticArg::trait_fulfillment_mismatch));

    for (kind, symbol) in related {
        let Some(anchor) = symbols.declaration_syntax_anchor(symbol) else {
            continue;
        };

        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            kind,
            SourceSpan::new(anchor.source_id(), anchor.range()),
        ));
    }

    Ok(diagnostic)
}
