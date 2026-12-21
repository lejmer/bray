use bray_bound_tree::BoundUnitKey;

use super::super::{CompilationFactKey, FactTaskIdentity};

/// Stable category for a compiler query runtime failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FactRuntimeErrorKind {
    /// A bounded runtime identity or counter could not represent another value.
    CapacityExhausted,
    /// The system could not start a thread to continue a deep chain of nested evaluations.
    EvaluationStackUnavailable,
}

/// Exact failure retained by the compiler's demand-driven query runtime.
///
/// The stable category is public while compilation-local keys, task identities, and fingerprints
/// remain private to the compilation that owns them.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FactRuntimeError {
    // Query errors sit on recursive compiler stacks, so private payload growth stays indirect.
    cause: Box<FactRuntimeFailure>,
}

impl FactRuntimeError {
    /// Returns the stable runtime failure category.
    pub fn kind(&self) -> FactRuntimeErrorKind {
        self.cause().kind()
    }

    pub(crate) fn cause(&self) -> &FactRuntimeFailure {
        &self.cause
    }
}

impl std::fmt::Display for FactRuntimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "compiler query runtime failure: {:?}", self.cause())
    }
}

impl std::error::Error for FactRuntimeError {}

impl From<FactRuntimeFailure> for FactRuntimeError {
    fn from(cause: FactRuntimeFailure) -> Self {
        Self { cause: Box::new(cause) }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum FactRuntimeFailure {
    CapacityExhausted {
        resource: CapacityResource,
        fact: Option<CompilationFactKey>,
        task: Option<FactTaskIdentity>,
    },
    UnitSourceCapacityExhausted {
        source_count: usize,
    },
    UnitIdentityCapacityExhausted {
        unit: BoundUnitKey,
        source_ordinal: u32,
    },
    EvaluationStackUnavailable {
        fact: CompilationFactKey,
        task: FactTaskIdentity,
        cause: bray_diagnostics::DiagnosticIoErrorKind,
    },
}

impl FactRuntimeFailure {
    const fn kind(&self) -> FactRuntimeErrorKind {
        match self {
            Self::CapacityExhausted { .. }
            | Self::UnitSourceCapacityExhausted { .. }
            | Self::UnitIdentityCapacityExhausted { .. } => FactRuntimeErrorKind::CapacityExhausted,
            Self::EvaluationStackUnavailable { .. } => FactRuntimeErrorKind::EvaluationStackUnavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum SynchronizationComponent {
    CancellationInterests,
    CellMap,
    EmbeddedConstantExpectations,
    FactCell,
    RuntimeDependencies,
    SchedulerSlots,
    TaskDependencies,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CapacityResource {
    CancellationInterestIdentity,
    CellMapAccessIdentity,
    SchedulerInteractiveStreak,
    SchedulerInteractiveWaiters,
    SchedulerOrdinaryWaiters,
    SchedulerWaitRegistrations,
    SchedulerActiveSlots,
    TaskIdentity,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum FactTaskPhase {
    Recording,
    Finished,
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum TaskOperation {
    Finish,
    RecordFact,
    RecordFixedInput,
    RecordFrozenFact,
    RecordInput,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum TaskLocalOperation {
    Capture,
    Current,
    Cycle,
    Enter,
    Inspect,
    Replace,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum SchedulerLocalOperation {
    CurrentPriority,
    Enter,
    Inspect,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum SchedulerCounter {
    ActiveSlots,
    InteractiveWaiters,
    OrdinaryWaiters,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum LocalStateFailure {
    BorrowConflict,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CancellationStateKind {
    Request,
    Shared,
}

#[cfg(test)]
mod tests {
    use super::{CapacityResource, FactRuntimeError, FactRuntimeErrorKind, FactRuntimeFailure};
    use crate::fact::{CompilationFactKey, FactTaskIdentity};
    use crate::test_support::callable_body_key;

    #[test]
    fn opaque_runtime_errors_keep_query_stack_frames_pointer_sized() {
        assert_eq!(std::mem::size_of::<FactRuntimeError>(), std::mem::size_of::<usize>());
    }

    #[test]
    fn public_kinds_project_every_private_cause_category() {
        let task = FactTaskIdentity(1);
        let fact = CompilationFactKey::SyntaxTree;
        let unit = callable_body_key(0);

        let failures = [
            (
                FactRuntimeFailure::CapacityExhausted {
                    resource: CapacityResource::TaskIdentity,
                    fact: Some(fact.clone()),
                    task: Some(task),
                },
                FactRuntimeErrorKind::CapacityExhausted,
            ),
            (
                FactRuntimeFailure::UnitSourceCapacityExhausted { source_count: 1 },
                FactRuntimeErrorKind::CapacityExhausted,
            ),
            (
                FactRuntimeFailure::UnitIdentityCapacityExhausted { unit: unit.clone(), source_ordinal: 1 },
                FactRuntimeErrorKind::CapacityExhausted,
            ),
        ];

        for (failure, expected) in failures {
            assert_eq!(FactRuntimeError::from(failure).kind(), expected);
        }
    }
}
