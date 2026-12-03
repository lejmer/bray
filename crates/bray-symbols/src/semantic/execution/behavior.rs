use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_symbols_derive::SemanticValue;

use crate::{
    AnySymbolId, CallableDependencyContracts, CallableExecution, CallableExecutionPromise,
    LifecycleObligationKind, PredicateSemanticSummary, SemanticIds, SymbolIds,
    TrustedCapabilityRequirement,
};

/// Whether checked execution can enter cancellation propagation for its current run.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CurrentRunCancellation {
    /// No checked path enters current-run cancellation.
    #[semantic(tag = 1)]
    NotEntered,
    /// At least one checked path can enter current-run cancellation.
    #[semantic(tag = 2)]
    MayEnter,
}

macro_rules! define_callable_requirement {
    ($name:ident, $documentation:literal) => {
        #[doc = $documentation]
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
        pub struct $name<I: SemanticIds = SymbolIds>(I::Symbol<AnySymbolId>);

        impl<I: SemanticIds> $name<I> {
            /// Creates a requirement for an exact semantic declaration.
            pub const fn new(declaration: I::Symbol<AnySymbolId>) -> Self {
                Self(declaration)
            }
        }

        impl $name {
            /// Returns the exact declaration that defines the requirement.
            pub const fn declaration(self) -> AnySymbolId {
                self.0
            }
        }
    };
}

define_callable_requirement!(
    CallableEffectRequirement,
    "One checked effect produced while executing a callable contract phase."
);
define_callable_requirement!(
    CallableCapabilityRequirement,
    "One checked capability required while executing a callable contract phase."
);
define_callable_requirement!(
    CallableExecutionRequirement,
    "One checked execution-lane predicate required by a callable contract phase."
);

/// A represented owner that an implicit consuming-receiver tail disposes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
struct ReceiverCleanup<I: SemanticIds>(I::Ty);

/// Caller-visible behavior and execution promises of one callable contract phase.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub struct CallablePhaseBehavior<I: SemanticIds = SymbolIds> {
    #[semantic(set)]
    predicate_requirements: Arc<[PredicateSemanticSummary<I>]>,
    #[semantic(set)]
    predicate_guarantees: Arc<[PredicateSemanticSummary<I>]>,
    #[semantic(set)]
    execution_properties: Arc<[crate::ExecutionProperty]>,
    #[semantic(set)]
    execution_promises: Arc<[CallableExecutionPromise<I>]>,
    #[semantic(set)]
    effects: Arc<[CallableEffectRequirement<I>]>,
    #[semantic(set)]
    capabilities: Arc<[CallableCapabilityRequirement<I>]>,
    #[semantic(set)]
    trusted_capabilities: Arc<[TrustedCapabilityRequirement<I>]>,
    #[semantic(set)]
    execution_requirements: Arc<[CallableExecutionRequirement<I>]>,
    #[semantic(set)]
    lifecycle_obligations: Arc<[LifecycleObligationKind]>,
    #[semantic(set)]
    receiver_cleanup: Arc<[ReceiverCleanup<I>]>,
    dependency_contract: I::DependencyContract,
    current_run_cancellation: CurrentRunCancellation,
    may_unwind: bool,
}

impl<I: SemanticIds> CallablePhaseBehavior<I> {
    /// Creates phase behavior as canonical semantic sets.
    pub fn new(
        effects: impl IntoIterator<Item = CallableEffectRequirement<I>>,
        capabilities: impl IntoIterator<Item = CallableCapabilityRequirement<I>>,
        trusted_capabilities: impl IntoIterator<Item = TrustedCapabilityRequirement<I>>,
        execution_requirements: impl IntoIterator<Item = CallableExecutionRequirement<I>>,
        lifecycle_obligations: impl IntoIterator<Item = LifecycleObligationKind>,
        dependency_contract: I::DependencyContract,
        current_run_cancellation: CurrentRunCancellation,
    ) -> Self {
        Self {
            predicate_requirements: Arc::new([]),
            predicate_guarantees: Arc::new([]),
            execution_properties: Arc::new([]),
            execution_promises: Arc::new([]),
            effects: sorted_unique_shared_slice(effects),
            capabilities: sorted_unique_shared_slice(capabilities),
            trusted_capabilities: sorted_unique_shared_slice(trusted_capabilities),
            execution_requirements: sorted_unique_shared_slice(execution_requirements),
            lifecycle_obligations: sorted_unique_shared_slice(lifecycle_obligations),
            receiver_cleanup: Arc::from([]),
            dependency_contract,
            current_run_cancellation,
            may_unwind: true,
        }
    }

    /// Attaches checked predicates in portable callable input coordinates.
    pub fn with_predicates(
        mut self,
        requirements: impl IntoIterator<Item = PredicateSemanticSummary<I>>,
        guarantees: impl IntoIterator<Item = PredicateSemanticSummary<I>>,
    ) -> Self {
        self.predicate_requirements = sorted_unique_shared_slice(requirements);
        self.predicate_guarantees = sorted_unique_shared_slice(guarantees);

        self
    }

    /// Returns obligations incurred before this phase begins.
    pub fn predicate_requirements(&self) -> &[PredicateSemanticSummary<I>] {
        &self.predicate_requirements
    }

    /// Whether invocation may need ordinary caller-side predicate evaluation.
    pub fn has_runtime_requirements(&self) -> bool {
        self.predicate_requirements
            .iter()
            .any(|predicate| predicate.requires_runtime_check())
    }

    /// Returns guarantees established by normal completion of this phase.
    pub fn predicate_guarantees(&self) -> &[PredicateSemanticSummary<I>] {
        &self.predicate_guarantees
    }

    /// Attaches execution promises that supplied implementations must establish separately.
    pub fn with_execution_properties(
        mut self,
        properties: impl IntoIterator<Item = crate::ExecutionProperty>,
    ) -> Self {
        self.execution_properties = sorted_unique_shared_slice(properties);

        self
    }

    /// Returns the execution promises on this phase's valid input domain.
    pub fn execution_properties(&self) -> &[crate::ExecutionProperty] {
        &self.execution_properties
    }

    /// Attaches execution promises whose additional entry predicates must be established by callers.
    pub fn with_execution_promises(
        mut self,
        promises: impl IntoIterator<Item = CallableExecutionPromise<I>>,
    ) -> Self {
        self.execution_promises = sorted_unique_shared_slice(promises);

        self
    }

    /// Returns conditional execution promises in portable callable input coordinates.
    pub fn execution_promises(&self) -> &[CallableExecutionPromise<I>] {
        &self.execution_promises
    }

    /// Creates behavior with no requirements other than its dependency template.
    pub fn empty(dependency_contract: I::DependencyContract) -> Self {
        Self::new(
            [],
            [],
            [],
            [],
            [],
            dependency_contract,
            CurrentRunCancellation::NotEntered,
        )
    }

    /// Returns checked effects in canonical semantic order.
    pub fn effects(&self) -> &[CallableEffectRequirement<I>] {
        &self.effects
    }

    /// Returns checked capabilities in canonical semantic order.
    pub fn capabilities(&self) -> &[CallableCapabilityRequirement<I>] {
        &self.capabilities
    }

    /// Returns trusted capability requirements in canonical semantic order.
    pub fn trusted_capabilities(&self) -> &[TrustedCapabilityRequirement<I>] {
        &self.trusted_capabilities
    }

    /// Replaces implementation authority without changing caller obligations.
    pub fn with_trusted_capabilities(
        mut self,
        capabilities: impl IntoIterator<Item = TrustedCapabilityRequirement<I>>,
    ) -> Self {
        self.trusted_capabilities = sorted_unique_shared_slice(capabilities);

        self
    }

    /// Returns execution-lane requirements in canonical semantic order.
    pub fn execution_requirements(&self) -> &[CallableExecutionRequirement<I>] {
        &self.execution_requirements
    }

    /// Retains the checked owners disposed by an implicit consuming-receiver tail.
    /// The tail executes in the consuming caller rather than the synchronous source body.
    pub fn with_receiver_cleanup(mut self, types: impl IntoIterator<Item = I::Ty>) -> Self {
        self.receiver_cleanup = sorted_unique_shared_slice(types.into_iter().map(ReceiverCleanup));

        self
    }

    /// Returns the remaining receiver owners on any reachable cleanup outcome.
    pub fn receiver_cleanup(&self) -> impl ExactSizeIterator<Item = I::Ty> {
        self.receiver_cleanup.iter().map(|owner| owner.0)
    }

    /// Returns lifecycle obligations in canonical semantic order.
    pub fn lifecycle_obligations(&self) -> &[LifecycleObligationKind] {
        &self.lifecycle_obligations
    }

    /// Returns the portable dependencies retained by this phase.
    pub const fn dependency_contract(&self) -> I::DependencyContract {
        self.dependency_contract
    }

    /// Attaches inferred abnormal-exit behavior on valid inputs, independent of termination.
    pub const fn with_may_unwind(mut self, may_unwind: bool) -> Self {
        self.may_unwind = may_unwind;

        self
    }

    /// Returns whether panic or cancellation can escape this phase.
    pub const fn may_unwind(&self) -> bool {
        self.may_unwind
    }

    /// Returns whether execution can enter cancellation for its current run.
    pub const fn current_run_cancellation(&self) -> CurrentRunCancellation {
        self.current_run_cancellation
    }

    /// Returns this phase behavior with a replacement portable dependency template.
    pub fn with_dependency_contract(
        mut self,
        dependency_contract: I::DependencyContract,
    ) -> Self {
        self.dependency_contract = dependency_contract;

        self
    }
}

/// Caller-visible behavior split across callable invocation and deferred execution.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub struct CallablePhaseBehaviors<I: SemanticIds = SymbolIds> {
    invocation: Arc<CallablePhaseBehavior<I>>,
    deferred_execution: Option<Arc<CallablePhaseBehavior<I>>>,
}

impl<I: SemanticIds> CallablePhaseBehaviors<I> {
    /// Preserves caller obligations through invocation and lazy body execution.
    pub fn with_predicates(
        mut self,
        requirements: impl IntoIterator<Item = PredicateSemanticSummary<I>>,
        guarantees: impl IntoIterator<Item = PredicateSemanticSummary<I>>,
    ) -> Self {
        let requirements = sorted_unique_shared_slice(requirements);
        let guarantees = sorted_unique_shared_slice(guarantees);

        Arc::make_mut(&mut self.invocation).predicate_requirements = Arc::clone(&requirements);

        match &mut self.deferred_execution {
            Some(body) => {
                let body = Arc::make_mut(body);

                body.predicate_requirements = requirements;
                body.predicate_guarantees = guarantees;
            }
            None => Arc::make_mut(&mut self.invocation).predicate_guarantees = guarantees,
        }

        self
    }

    /// Attaches promises to ordinary body execution, including deferred async execution.
    pub fn with_execution_properties(
        mut self,
        properties: impl IntoIterator<Item = crate::ExecutionProperty>,
    ) -> Self {
        let body = self
            .deferred_execution
            .as_mut()
            .unwrap_or(&mut self.invocation);

        Arc::make_mut(body).execution_properties = sorted_unique_shared_slice(properties);

        self
    }

    /// Attaches conditional promises to the phase that executes the callable body.
    pub fn with_execution_promises(
        mut self,
        promises: impl IntoIterator<Item = CallableExecutionPromise<I>>,
    ) -> Self {
        let body = self
            .deferred_execution
            .as_mut()
            .unwrap_or(&mut self.invocation);

        Arc::make_mut(body).execution_promises = sorted_unique_shared_slice(promises);

        self
    }

    /// Attaches implementation authority to the phase that executes the body.
    pub fn with_trusted_capabilities(
        mut self,
        capabilities: impl IntoIterator<Item = TrustedCapabilityRequirement<I>>,
    ) -> Self {
        let body = self
            .deferred_execution
            .as_mut()
            .unwrap_or(&mut self.invocation);

        let behavior = Arc::make_mut(body);

        behavior.trusted_capabilities = sorted_unique_shared_slice(capabilities);

        self
    }

    /// Creates behavior for an immediately executing callable.
    pub fn synchronous(invocation: CallablePhaseBehavior<I>) -> Self {
        Self {
            invocation: Arc::new(invocation),
            deferred_execution: None,
        }
    }

    /// Creates behavior for lazy async invocation and deferred body execution.
    pub fn asynchronous(
        invocation: CallablePhaseBehavior<I>,
        deferred_execution: CallablePhaseBehavior<I>,
    ) -> Self {
        Self {
            invocation: Arc::new(invocation),
            deferred_execution: Some(Arc::new(deferred_execution)),
        }
    }

    /// Creates empty phase behavior with the supplied dependency templates.
    pub fn empty(dependencies: CallableDependencyContracts<I>) -> Self {
        let invocation = CallablePhaseBehavior::empty(dependencies.invocation());

        match dependencies.deferred_execution() {
            Some(deferred) => {
                Self::asynchronous(invocation, CallablePhaseBehavior::empty(deferred))
            }
            None => Self::synchronous(invocation),
        }
    }

    /// Returns behavior incurred while invoking the callable.
    pub fn invocation(&self) -> &CallablePhaseBehavior<I> {
        &self.invocation
    }

    /// Replaces the invocation's inferred unwind behavior while retaining its other contracts.
    pub fn with_invocation_may_unwind(mut self, may_unwind: bool) -> Self {
        Arc::make_mut(&mut self.invocation).may_unwind = may_unwind;

        self
    }

    /// Replaces the invocation's current-run cancellation while retaining its other contracts.
    pub fn with_invocation_current_run_cancellation(
        mut self,
        cancellation: CurrentRunCancellation,
    ) -> Self {
        Arc::make_mut(&mut self.invocation).current_run_cancellation = cancellation;

        self
    }

    /// Returns the cancellation that a selected signature establishes before its body is checked.
    /// Only a total Bray invocation, or a foreign one, excludes current-run cancellation.
    pub fn with_signature_cancellation(self, abi: crate::CallableAbi) -> Self {
        let total = self
            .invocation
            .execution_properties()
            .contains(&crate::ExecutionProperty::Total);

        let cancellation = if abi == crate::CallableAbi::Bray && !total {
            CurrentRunCancellation::MayEnter
        } else {
            CurrentRunCancellation::NotEntered
        };

        self.with_invocation_current_run_cancellation(cancellation)
    }

    /// Returns behavior retained until deferred async execution.
    pub fn deferred_execution(&self) -> Option<&CallablePhaseBehavior<I>> {
        self.deferred_execution.as_deref()
    }

    /// Returns the behavior of each phase in execution order.
    pub fn phases(&self) -> impl Iterator<Item = &CallablePhaseBehavior<I>> {
        std::iter::once(self.invocation()).chain(self.deferred_execution())
    }

    /// Whether any phase declares an execution property, with or without conditions.
    pub fn promises_execution(&self) -> bool {
        self.phases().any(|phase| !phase.execution_properties.is_empty() || !phase.execution_promises.is_empty())
    }

    /// Replaces implicit receiver cleanup on the phase that executes the callable body.
    pub fn with_receiver_cleanup(mut self, types: impl IntoIterator<Item = I::Ty>) -> Self {
        let body = self
            .deferred_execution
            .as_mut()
            .unwrap_or(&mut self.invocation);

        Arc::make_mut(body).receiver_cleanup = sorted_unique_shared_slice(types.into_iter().map(ReceiverCleanup));

        self
    }

    /// Returns the callable execution mode implied by the phase shape.
    pub const fn execution(&self) -> CallableExecution {
        match self.deferred_execution {
            Some(_) => CallableExecution::Asynchronous,
            None => CallableExecution::Synchronous,
        }
    }

    /// Returns portable dependency templates for both callable phases.
    pub fn dependency_contracts(&self) -> CallableDependencyContracts<I> {
        match self.deferred_execution() {
            Some(deferred) => CallableDependencyContracts::asynchronous(
                self.invocation().dependency_contract(),
                deferred.dependency_contract(),
            ),
            None => {
                CallableDependencyContracts::synchronous(self.invocation().dependency_contract())
            }
        }
    }

    /// Replaces both phase dependency templates when the execution shape matches.
    pub fn try_with_dependency_contracts(
        &self,
        dependencies: CallableDependencyContracts<I>,
    ) -> Option<Self> {
        // The updated value owns its Arc-backed phase snapshots independently of `self`.
        match (self.deferred_execution(), dependencies.deferred_execution()) {
            (Some(deferred), Some(dependency)) => Some(Self::asynchronous(
                self.invocation()
                    .clone()
                    .with_dependency_contract(dependencies.invocation()),
                deferred.clone().with_dependency_contract(dependency),
            )),
            (None, None) => Some(Self::synchronous(
                self.invocation()
                    .clone()
                    .with_dependency_contract(dependencies.invocation()),
            )),
            (Some(_), None) | (None, Some(_)) => None,
        }
    }
}
