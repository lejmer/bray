use serde::Serialize;

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticGenericConstraintMismatchJson {
    Count {
        required: u64,
        provided: u64,
    },
    Ordinal {
        index: u64,
    },
    Category {
        index: u64,
        required: &'static str,
        provided: &'static str,
    },
    Predicate {
        index: u64,
    },
    TraitSatisfaction {
        index: u64,
    },
    TypeEquality {
        index: u64,
    },
    Condition {
        index: u64,
    },
}

impl DiagnosticGenericConstraintMismatchJson {
    pub(in crate::output::diagnostic::json) fn from_mismatch(
        mismatch: &bray_diagnostics::DiagnosticGenericConstraintMismatch,
    ) -> Self {
        use bray_diagnostics::DiagnosticGenericConstraintMismatch as Mismatch;

        match mismatch {
            Mismatch::Count { required, provided } => Self::Count { required: *required, provided: *provided },
            Mismatch::Ordinal(index) => Self::Ordinal { index: *index },
            Mismatch::Category { index, required, provided } => Self::Category {
                index: *index,
                required: constraint_category_key(*required),
                provided: constraint_category_key(*provided),
            },
            Mismatch::Predicate(index) => Self::Predicate { index: *index },
            Mismatch::TraitSatisfaction(index) => Self::TraitSatisfaction { index: *index },
            Mismatch::TypeEquality(index) => Self::TypeEquality { index: *index },
            Mismatch::Condition(index) => Self::Condition { index: *index },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticCallableContractMismatchJson {
    AddedRequirement {
        index: u64,
    },
    HiddenEnd {
        index: u64,
    },
    Behavior {
        phase: &'static str,
        component: &'static str,
    },
    DeferredExecutionPresence,
    WeakerAccessClauses,
}

impl DiagnosticCallableContractMismatchJson {
    pub(in crate::output::diagnostic::json) fn from_mismatch(
        mismatch: &bray_diagnostics::DiagnosticCallableContractMismatch,
    ) -> Self {
        use bray_diagnostics::DiagnosticCallableContractMismatch as Mismatch;

        match mismatch {
            Mismatch::AddedRequirement { index } => Self::AddedRequirement { index: *index },
            Mismatch::HiddenEnd { index } => Self::HiddenEnd { index: *index },
            Mismatch::Behavior { phase, component } => Self::Behavior {
                phase: callable_behavior_phase_key(*phase),
                component: callable_behavior_component_key(*component),
            },
            Mismatch::DeferredExecutionPresence => Self::DeferredExecutionPresence,
            Mismatch::WeakerAccessClauses => Self::WeakerAccessClauses,
        }
    }
}

pub(in crate::output::diagnostic::json) const fn generic_parameter_category_key(
    value: bray_diagnostics::DiagnosticGenericParameterCategory,
) -> &'static str {
    match value {
        bray_diagnostics::DiagnosticGenericParameterCategory::Type => "type",
        bray_diagnostics::DiagnosticGenericParameterCategory::Constant => "constant",
    }
}

const fn constraint_category_key(value: bray_diagnostics::DiagnosticConstraintCategory) -> &'static str {
    match value {
        bray_diagnostics::DiagnosticConstraintCategory::Predicate => "predicate",
        bray_diagnostics::DiagnosticConstraintCategory::TraitSatisfaction => "trait_satisfaction",
        bray_diagnostics::DiagnosticConstraintCategory::TypeEquality => "type_equality",
        bray_diagnostics::DiagnosticConstraintCategory::Condition => "condition",
    }
}

pub(in crate::output::diagnostic::json) const fn callable_behavior_phase_key(
    value: bray_diagnostics::DiagnosticCallableBehaviorPhase,
) -> &'static str {
    match value {
        bray_diagnostics::DiagnosticCallableBehaviorPhase::Invocation => "invocation",
        bray_diagnostics::DiagnosticCallableBehaviorPhase::DeferredExecution => "deferred_execution",
    }
}

pub(in crate::output::diagnostic::json) const fn callable_behavior_component_key(
    value: bray_diagnostics::DiagnosticCallableBehaviorComponent,
) -> &'static str {
    match value {
        bray_diagnostics::DiagnosticCallableBehaviorComponent::TrustedCapabilities => "trusted_capabilities",
        bray_diagnostics::DiagnosticCallableBehaviorComponent::ExecutionRequirements => "execution_requirements",
    }
}

pub(in crate::output::diagnostic::json) const fn receiver_mode_key(
    value: bray_diagnostics::DiagnosticReceiverMode,
) -> &'static str {
    match value {
        bray_diagnostics::DiagnosticReceiverMode::Shared => "shared",
        bray_diagnostics::DiagnosticReceiverMode::Mutable => "mutable",
        bray_diagnostics::DiagnosticReceiverMode::Consuming => "consuming",
        bray_diagnostics::DiagnosticReceiverMode::ConsumingMutable => "consuming_mutable",
    }
}
