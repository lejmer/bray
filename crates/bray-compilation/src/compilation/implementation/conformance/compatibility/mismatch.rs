use bray_symbols::{
    CallableAbi, CallableConstness, CallableExecution, CallableParameterMode, CallablePosition, CallableTrust,
    ReceiverMode, TypeExpressionTemplate,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum GenericParameterCategory {
    Type,
    Constant,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum GenericSurfaceMismatch {
    FulfillmentIsNotGeneric,
    ParameterCount {
        required: usize,
        provided: usize,
    },
    ParameterCategory {
        ordinal: usize,
        required: GenericParameterCategory,
        provided: GenericParameterCategory,
    },
    ConstantParameterType {
        ordinal: usize,
        required: TypeExpressionTemplate,
        provided: TypeExpressionTemplate,
    },
    Constraints(GenericConstraintMismatch),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum ConstraintCategory {
    Predicate,
    TraitSatisfaction,
    TypeEquality,
    Condition,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum GenericConstraintMismatch {
    Count {
        required: usize,
        provided: usize,
    },
    Ordinal {
        index: usize,
    },
    Category {
        index: usize,
        required: ConstraintCategory,
        provided: ConstraintCategory,
    },
    Predicate {
        index: usize,
    },
    TraitSatisfaction {
        index: usize,
    },
    TypeEquality {
        index: usize,
    },
    Condition {
        index: usize,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum CallableBehaviorPhase {
    Invocation,
    DeferredExecution,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum CallableBehaviorComponent {
    TrustedCapabilities,
    ExecutionRequirements,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum CallableContractMismatch {
    /// The implementation member asks its callers for more than the trait member does.
    AddedRequirement {
        index: usize,
    },
    /// The implementation member ends a trusted condition that it requires, and the trait member doesn't say so.
    HiddenEnd {
        index: usize,
    },
    Behavior {
        phase: CallableBehaviorPhase,
        component: CallableBehaviorComponent,
    },
    DeferredExecutionPresence,
    /// The access clauses of a restated member promise less than those of the trait member.
    WeakerAccessClauses,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::compilation::implementation::conformance) enum TraitFulfillmentMismatch {
    MemberCategory,
    Generic(GenericSurfaceMismatch),
    Receiver {
        required: Option<ReceiverMode>,
        provided: Option<ReceiverMode>,
    },
    CallableConstness {
        required: CallableConstness,
        provided: CallableConstness,
    },
    CallableExecution {
        required: CallableExecution,
        provided: CallableExecution,
    },
    CallableTrust {
        required: CallableTrust,
        provided: CallableTrust,
    },
    CallableAbi {
        required: CallableAbi,
        provided: CallableAbi,
    },
    CallableParameterCount {
        required: usize,
        provided: usize,
    },
    CallableParameterName {
        ordinal: usize,
        required: bray_diagnostics::DiagnosticName,
        provided: bray_diagnostics::DiagnosticName,
    },
    CallableParameterPosition {
        ordinal: usize,
        required: CallablePosition,
        provided: CallablePosition,
    },
    CallableParameterMode {
        ordinal: usize,
        required: CallableParameterMode,
        provided: CallableParameterMode,
    },
    CallableParameterType {
        ordinal: usize,
        required: TypeExpressionTemplate,
        provided: TypeExpressionTemplate,
    },
    CallableResultType {
        required: TypeExpressionTemplate,
        provided: TypeExpressionTemplate,
    },
    CallableParameterDefault {
        ordinal: usize,
        required: bool,
        provided: bool,
    },
    CallableContract(CallableContractMismatch),
    ConstantType {
        required: TypeExpressionTemplate,
        provided: TypeExpressionTemplate,
    },
    TypeValueUnavailable,
    PredicateTrust {
        required: bool,
        provided: bool,
    },
    PredicateParameterCount {
        required: usize,
        provided: usize,
    },
    PredicateParameterName {
        ordinal: usize,
        required: bray_diagnostics::DiagnosticName,
        provided: bray_diagnostics::DiagnosticName,
    },
    PredicateParameterType {
        ordinal: usize,
        required: TypeExpressionTemplate,
        provided: TypeExpressionTemplate,
    },
}
