use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;

use bray_symbols_derive::SemanticValue;

use crate::{
    ExecutionProperty, PredicateSemanticSummary, SemanticIds, SymbolIds, SymbolOrdinal, TraitCallableMemberSymbolId,
};

/// An exact execution promise identified in its owning callable's contract.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(instance(C = SymbolOrdinal))]
pub enum CallableExecutionObligation<C> {
    /// A property on every valid input, or on one identified entry domain.
    #[semantic(tag = 1)]
    Property(ExecutionProperty, Option<C>),
    /// A normal-completion predicate.
    #[semantic(tag = 2)]
    Postcondition(C),
}

impl<C: Copy> CallableExecutionObligation<C> {
    /// Returns the property when this is an execution obligation.
    pub const fn property(self) -> Option<ExecutionProperty> {
        match self {
            Self::Property(property, _) => Some(property),
            Self::Postcondition(_) => None,
        }
    }
}

/// Promises that hold for the generic arguments that meet some static conditions, when the caller establishes additional
/// entry predicates.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableExecutionPromise<I: SemanticIds = SymbolIds> {
    #[semantic(set)]
    conditions: Arc<[crate::CheckedConstraintKind<I>]>,
    #[semantic(set)]
    entry: Arc<[PredicateSemanticSummary<I>]>,
    #[semantic(set)]
    properties: Arc<[ExecutionProperty]>,
    /// What a call can keep and change then, within what the callable allows everywhere. There are no clauses when the
    /// entry predicates don't limit it.
    clauses: crate::AccessClauses<I>,
    /// What holds when the call completes. Only static conditions limit it: a condition on the inputs of a call is part of
    /// the guarantee.
    #[semantic(set)]
    guarantees: Arc<[PredicateSemanticSummary<I>]>,
}

impl<I: SemanticIds> CallableExecutionPromise<I> {
    /// Promises `properties` whenever every entry predicate holds.
    pub fn new(
        entry: impl IntoIterator<Item = PredicateSemanticSummary<I>>,
        properties: impl IntoIterator<Item = ExecutionProperty>,
    ) -> Self {
        Self {
            conditions: Arc::from([]),
            entry: sorted_unique_shared_slice(entry),
            properties: sorted_unique_shared_slice(properties),
            clauses: crate::AccessClauses::default(),
            guarantees: Arc::from([]),
        }
    }

    /// Limits the promise to the generic arguments that meet every condition.
    #[must_use]
    pub fn with_conditions(mut self, conditions: impl IntoIterator<Item = crate::CheckedConstraintKind<I>>) -> Self {
        self.conditions = sorted_unique_shared_slice(conditions);

        self
    }

    /// Attaches what holds when a call completes.
    #[must_use]
    pub fn with_guarantees(mut self, guarantees: impl IntoIterator<Item = PredicateSemanticSummary<I>>) -> Self {
        self.guarantees = sorted_unique_shared_slice(guarantees);

        self
    }

    /// Attaches what a call can keep and change whenever every entry predicate holds.
    #[must_use]
    pub fn with_clauses(mut self, clauses: crate::AccessClauses<I>) -> Self {
        self.clauses = clauses;

        self
    }

    /// Returns what the generic arguments must meet for the promise to hold. Nothing relies on a promise before they do.
    pub fn conditions(&self) -> &[crate::CheckedConstraintKind<I>] {
        &self.conditions
    }

    /// Returns what holds when a call completes.
    pub fn guarantees(&self) -> &[PredicateSemanticSummary<I>] {
        &self.guarantees
    }

    /// Whether the promise says nothing.
    pub fn is_empty(&self) -> bool {
        self.properties.is_empty() && self.clauses.is_empty() && self.guarantees.is_empty()
    }

    /// Returns the predicates a caller establishes to rely on the promise.
    pub fn entry(&self) -> &[PredicateSemanticSummary<I>] {
        &self.entry
    }

    /// Returns the promised execution properties.
    pub fn properties(&self) -> &[ExecutionProperty] {
        &self.properties
    }

    /// Whether the promise includes a property.
    pub fn promises(&self, property: ExecutionProperty) -> bool {
        self.properties.iter().any(|promised| promised.implies(property))
    }

    /// Returns what a call can keep and change whenever every entry predicate holds.
    pub const fn clauses(&self) -> &crate::AccessClauses<I> {
        &self.clauses
    }
}

/// Guarantees sharing one conjunction of execution-entry conditions.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableExecutionDomain<I: SemanticIds = SymbolIds> {
    /// Stable position in the callable's execution domains.
    pub ordinal: SymbolOrdinal,
    /// Common requirements and enclosing guards, observed at entry.
    pub entry: Arc<[I::ConstantTerm]>,
    /// Independent promises on the entry domain.
    #[semantic(set)]
    pub properties: Arc<[ExecutionProperty]>,
    /// Completion predicates with ordinals unique within the callable.
    pub postconditions: Arc<[(SymbolOrdinal, I::ConstantTerm)]>,
    /// What a call can keep and change on the entry domain, within what the declaration allows everywhere. There are no
    /// clauses when the domain doesn't limit it.
    pub clauses: crate::AccessClauses<I>,
}

impl<I: SemanticIds> CallableExecutionDomain<I> {
    /// Whether the domain adds no entry condition beyond the supplied requirements.
    pub fn requires_only(&self, requirements: &std::collections::BTreeSet<I::ConstantTerm>) -> bool {
        self.entry.iter().all(|term| requirements.contains(term))
    }
}

/// A selected proof target retaining either a callable instance or its opaque type.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableExecutionTarget<I: SemanticIds = SymbolIds> {
    /// An exact declaration and generic substitution.
    #[semantic(tag = 1)]
    Callable(I::CallableInstance),
    /// A selected trait method whose implementation supplies the retained proof premise.
    #[semantic(tag = 2)]
    Requirement {
        /// The abstract method with its exact generic substitution.
        callable: I::CallableInstance,
        /// The subject and trait application used by ordinary implementation selection.
        requirement: I::ImplementationRequirement,
    },
    /// An opaque callable contract, which can support purity but not a new completion proof.
    #[semantic(tag = 3)]
    Indirect(I::Ty),
}

/// What a callable's declaration promises about its execution. The check of its body keeps the promises, so a
/// caller relies on them as declared.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableExecutionContract<I: SemanticIds = SymbolIds> {
    /// Declared input domains, including their completion predicates.
    pub domains: Arc<[CallableExecutionDomain<I>]>,
    /// What the declaration promises only for some generic arguments.
    pub conditional: Arc<[ConditionalExecutionContract<I>]>,
    /// The calls that the body makes through its constraints, when the export knows them. Without them, the body can call
    /// every member with anything.
    pub constraint_calls: Option<Arc<[ConstraintCall<I>]>>,
}

/// What a callable's declaration promises in a `when(...)` group with a static guard, for the generic arguments that meet
/// the guard.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct ConditionalExecutionContract<I: SemanticIds = SymbolIds> {
    /// What each static guard on the way to the group requires of the generic arguments.
    pub conditions: Arc<[crate::CheckedConstraintKind<I>]>,
    /// The completion predicates that hold there besides the callable's own.
    pub postconditions: Arc<[crate::CallableContractClause<I>]>,
    /// The input domains of the group. The entry of each leaves out the requirements of the callable.
    pub domains: Arc<[CallableExecutionDomain<I>]>,
}

/// A member of a trait that generic code calls because one of its constraints requires the trait. A caller that gives the
/// constraint an implementation needs this to see that a cycle through both of them ends.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct ConstraintCall<I: SemanticIds = SymbolIds> {
    /// What the constraint asks for, in terms of the generic parameters of the declaration.
    pub constraint: I::ImplementationRequirement,
    /// The called member of the trait.
    pub member: I::Symbol<TraitCallableMemberSymbolId>,
    /// For each input of the member, how everything that it contains compares to what each input of the generic code
    /// contains.
    pub inputs: Arc<[Arc<[SizeChange]>]>,
}

/// How the size of one value compares to that of another one. The worst comes last.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum SizeChange {
    /// It is smaller.
    #[semantic(tag = 1)]
    Smaller,
    /// It isn't larger.
    #[semantic(tag = 2)]
    NotLarger,
    /// Nothing is known about it.
    #[semantic(tag = 3)]
    Unknown,
}

impl SizeChange {
    /// Returns how the first size compares to the last one, when `self` compares it to one between them and `next`
    /// compares that one to the last.
    pub const fn then(self, next: Self) -> Self {
        match (self, next) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::NotLarger, Self::NotLarger) => Self::NotLarger,
            _ => Self::Smaller,
        }
    }
}

impl<I: SemanticIds> Default for CallableExecutionContract<I> {
    fn default() -> Self {
        Self {
            domains: Arc::from([]),
            conditional: Arc::from([]),
            constraint_calls: None,
        }
    }
}
