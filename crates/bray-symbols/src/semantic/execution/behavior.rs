use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_symbols_derive::SemanticValue;

use crate::{
    AnySymbolId, CallableExecution, CallableExecutionPromise, PredicateSemanticSummary, SemanticIds, StaticSymbolId,
    SymbolIds, TrustedCapabilityRequirement,
};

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
    CallableExecutionRequirement,
    "One checked execution-lane predicate required by a callable contract phase."
);

/// One static that running a body can reach.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct StaticDependency<I: SemanticIds = SymbolIds>(I::Symbol<StaticSymbolId>);

impl<I: SemanticIds> StaticDependency<I> {
    /// Names the static that the body reaches.
    pub const fn new(declaration: I::Symbol<StaticSymbolId>) -> Self {
        Self(declaration)
    }
}

impl StaticDependency {
    /// Returns the static that the body reaches.
    pub const fn declaration(self) -> StaticSymbolId {
        self.0
    }
}

/// Caller-visible behavior and execution promises of one callable contract phase.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Behavior)]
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
    trusted_capabilities: Arc<[TrustedCapabilityRequirement<I>]>,
    #[semantic(set)]
    execution_requirements: Arc<[CallableExecutionRequirement<I>]>,
    #[semantic(set)]
    static_dependencies: Arc<[StaticDependency<I>]>,
    clauses: crate::AccessClauses<I>,
    may_unwind: bool,
}

impl<I: SemanticIds> CallablePhaseBehavior<I> {
    /// Creates phase behavior as canonical semantic sets.
    pub fn new(
        trusted_capabilities: impl IntoIterator<Item = TrustedCapabilityRequirement<I>>,
        execution_requirements: impl IntoIterator<Item = CallableExecutionRequirement<I>>,
    ) -> Self {
        Self {
            predicate_requirements: Arc::new([]),
            predicate_guarantees: Arc::new([]),
            execution_properties: Arc::new([]),
            execution_promises: Arc::new([]),
            trusted_capabilities: sorted_unique_shared_slice(trusted_capabilities),
            execution_requirements: sorted_unique_shared_slice(execution_requirements),
            static_dependencies: Arc::new([]),
            clauses: crate::AccessClauses::default(),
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

    /// Whether invocation may check an asserted requirement at runtime.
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
    pub fn with_execution_properties(mut self, properties: impl IntoIterator<Item = crate::ExecutionProperty>) -> Self {
        self.execution_properties = sorted_unique_shared_slice(properties);

        self
    }

    /// Returns the execution promises on this phase's valid input domain.
    pub fn execution_properties(&self) -> &[crate::ExecutionProperty] {
        &self.execution_properties
    }

    /// Whether execution has a property for every valid input.
    pub fn promises(&self, property: crate::ExecutionProperty) -> bool {
        self.execution_properties.iter().any(|promised| promised.implies(property))
    }

    /// Attaches execution promises whose additional entry predicates must be established by callers.
    pub fn with_execution_promises(mut self, promises: impl IntoIterator<Item = CallableExecutionPromise<I>>) -> Self {
        self.execution_promises = sorted_unique_shared_slice(promises);

        self
    }

    /// Returns the promises that calls rely on when they establish the entry predicates, without those that still depend on
    /// static conditions.
    pub fn settled_promises(&self) -> impl Iterator<Item = &CallableExecutionPromise<I>> {
        self.execution_promises.iter().filter(|promise| promise.conditions().is_empty())
    }

    /// Returns conditional execution promises in portable callable input coordinates.
    pub fn execution_promises(&self) -> &[CallableExecutionPromise<I>] {
        &self.execution_promises
    }

    /// Creates behavior with no requirements.
    pub fn empty() -> Self {
        Self::new([], [])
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

    /// Attaches the statics that running this phase can reach.
    pub fn with_static_dependencies(mut self, dependencies: impl IntoIterator<Item = StaticDependency<I>>) -> Self {
        self.static_dependencies = sorted_unique_shared_slice(dependencies);

        self
    }

    /// Returns the statics that running this phase can reach.
    pub fn static_dependencies(&self) -> &[StaticDependency<I>] {
        &self.static_dependencies
    }

    /// Attaches the clauses that say what this phase's result depends on and what it can change.
    pub fn with_clauses(mut self, clauses: crate::AccessClauses<I>) -> Self {
        self.clauses = clauses;

        self
    }

    /// Returns the clauses that say what this phase's result depends on and what it can change.
    pub const fn clauses(&self) -> &crate::AccessClauses<I> {
        &self.clauses
    }

    /// Attaches whether the declaration lets a panic or a cancellation leave this phase.
    pub const fn with_may_unwind(mut self, may_unwind: bool) -> Self {
        self.may_unwind = may_unwind;

        self
    }

    /// Returns whether panic or cancellation can escape this phase.
    pub const fn may_unwind(&self) -> bool {
        self.may_unwind
    }
}

/// Caller-visible behavior split across callable invocation and deferred execution.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Behavior)]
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
    pub fn with_execution_properties(mut self, properties: impl IntoIterator<Item = crate::ExecutionProperty>) -> Self {
        let body = self.deferred_execution.as_mut().unwrap_or(&mut self.invocation);

        Arc::make_mut(body).execution_properties = sorted_unique_shared_slice(properties);

        self
    }

    /// Attaches conditional promises to the phase that executes the callable body.
    pub fn with_execution_promises(mut self, promises: impl IntoIterator<Item = CallableExecutionPromise<I>>) -> Self {
        let body = self.deferred_execution.as_mut().unwrap_or(&mut self.invocation);

        Arc::make_mut(body).execution_promises = sorted_unique_shared_slice(promises);

        self
    }

    /// Turns the promises whose static conditions all hold into promises for every call, or for every call that
    /// establishes their entry predicates.
    pub fn with_held_conditions<E>(
        mut self,
        mut holds: impl FnMut(crate::CheckedConstraintKind<I>) -> Result<bool, E>,
    ) -> Result<Self, E> {
        let mut kept = Vec::new();
        let mut held = Vec::new();

        for promise in self.body().execution_promises.iter() {
            let mut is_held = !promise.conditions().is_empty();

            for condition in promise.conditions() {
                is_held = is_held && holds(*condition)?;
            }

            if is_held {
                held.push(promise.clone().with_conditions([]));
            } else {
                kept.push(promise.clone());
            }
        }

        if held.is_empty() {
            return Ok(self);
        }

        self = self.with_execution_promises(kept);

        for promise in held {
            self = self.with_promise(promise);
        }

        Ok(self)
    }

    /// Adds a promise that depends on no static condition.
    pub fn with_promise(mut self, promise: CallableExecutionPromise<I>) -> Self {
        let body = Arc::make_mut(self.deferred_execution.as_mut().unwrap_or(&mut self.invocation));

        body.predicate_guarantees =
            sorted_unique_shared_slice(body.predicate_guarantees.iter().chain(promise.guarantees()).cloned());

        if promise.entry().is_empty() {
            body.execution_properties =
                sorted_unique_shared_slice(body.execution_properties.iter().chain(promise.properties()).copied());

            body.clauses = body.clauses.narrowed_by(promise.clauses());
        } else {
            let promise = promise.with_guarantees([]);

            body.execution_promises =
                sorted_unique_shared_slice(body.execution_promises.iter().cloned().chain([promise]));
        }

        self
    }

    /// Attaches implementation authority to the phase that executes the body.
    pub fn with_trusted_capabilities(
        mut self,
        capabilities: impl IntoIterator<Item = TrustedCapabilityRequirement<I>>,
    ) -> Self {
        let body = self.deferred_execution.as_mut().unwrap_or(&mut self.invocation);

        let behavior = Arc::make_mut(body);

        behavior.trusted_capabilities = sorted_unique_shared_slice(capabilities);

        self
    }

    /// Attaches the clauses that say what the body's result depends on and what the body can change.
    pub fn with_clauses(mut self, clauses: crate::AccessClauses<I>) -> Self {
        let body = self.deferred_execution.as_mut().unwrap_or(&mut self.invocation);

        Arc::make_mut(body).clauses = clauses;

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
    pub fn asynchronous(invocation: CallablePhaseBehavior<I>, deferred_execution: CallablePhaseBehavior<I>) -> Self {
        Self {
            invocation: Arc::new(invocation),
            deferred_execution: Some(Arc::new(deferred_execution)),
        }
    }

    /// Creates phase behavior without requirements for one execution mode.
    pub fn empty(execution: CallableExecution) -> Self {
        let invocation = CallablePhaseBehavior::empty();

        match execution {
            CallableExecution::Asynchronous => Self::asynchronous(invocation, CallablePhaseBehavior::empty()),
            CallableExecution::Synchronous => Self::synchronous(invocation),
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

    /// Returns the behavior of the phase that executes the body.
    pub fn body(&self) -> &CallablePhaseBehavior<I> {
        self.deferred_execution().unwrap_or(self.invocation())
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
        self.phases()
            .any(|phase| !phase.execution_properties.is_empty() || !phase.execution_promises.is_empty())
    }

    /// Returns the callable execution mode implied by the phase shape.
    pub const fn execution(&self) -> CallableExecution {
        match self.deferred_execution {
            Some(_) => CallableExecution::Asynchronous,
            None => CallableExecution::Synchronous,
        }
    }
}
