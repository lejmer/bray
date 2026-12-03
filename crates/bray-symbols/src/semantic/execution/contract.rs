use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;

use bray_symbols_derive::SemanticValue;

use crate::{ExecutionProperty, PredicateSemanticSummary, SemanticIds, SymbolIds, SymbolOrdinal};

/// Maximum condition traversal shared by proof normalization and portable validation.
pub const EXECUTION_CONDITION_WORK_LIMIT: usize = 128;

/// An exact execution promise identified in its owning callable's contract.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(instance(C = SymbolOrdinal))]
pub enum CallableExecutionObligation<C> {
    /// A property on every valid input, or on one identified entry domain.
    #[semantic(tag = 1)]
    Property(ExecutionProperty, Option<C>),
    /// Deterministic observation relative to direct mutable input referents.
    /// This internal proof does not establish caller-visible purity.
    #[semantic(tag = 2)]
    Observation,
    /// Completion of a checked observational provider, retaining implementation premises.
    #[semantic(tag = 3)]
    Termination,
    /// Every successful step progresses a finite retained cursor.
    #[semantic(tag = 4)]
    FiniteIteration,
    /// A normal-completion predicate.
    #[semantic(tag = 5)]
    Postcondition(C),
}

impl<C: Copy> CallableExecutionObligation<C> {
    /// Whether this is checked implementation metadata rather than a source execution promise.
    pub const fn is_internal(self) -> bool {
        matches!(
            self,
            Self::Observation | Self::Termination | Self::FiniteIteration
        )
    }

    /// Whether a proof cycle would assume its own completion.
    pub const fn requires_acyclic_proof(self) -> bool {
        !matches!(
            self,
            Self::Property(ExecutionProperty::Pure, _) | Self::Observation
        )
    }

    /// Returns the property when this is an execution obligation.
    pub const fn property(self) -> Option<ExecutionProperty> {
        match self {
            Self::Property(property, _) => Some(property),
            Self::Postcondition(_)
            | Self::Observation
            | Self::Termination
            | Self::FiniteIteration => None,
        }
    }
}

/// Execution promises that hold when the caller establishes additional entry predicates.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableExecutionPromise<I: SemanticIds = SymbolIds> {
    #[semantic(set)]
    entry: Arc<[PredicateSemanticSummary<I>]>,
    #[semantic(set)]
    properties: Arc<[ExecutionProperty]>,
}

impl<I: SemanticIds> CallableExecutionPromise<I> {
    /// Promises `properties` whenever every entry predicate holds.
    pub fn new(
        entry: impl IntoIterator<Item = PredicateSemanticSummary<I>>,
        properties: impl IntoIterator<Item = ExecutionProperty>,
    ) -> Self {
        Self {
            entry: sorted_unique_shared_slice(entry),
            properties: sorted_unique_shared_slice(properties),
        }
    }

    /// Returns the predicates a caller establishes to rely on the promise.
    pub fn entry(&self) -> &[PredicateSemanticSummary<I>] {
        &self.entry
    }

    /// Returns the promised execution properties.
    pub fn properties(&self) -> &[ExecutionProperty] {
        &self.properties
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
}

impl<I: SemanticIds> CallableExecutionDomain<I> {
    /// Whether the domain adds no entry condition beyond the supplied requirements.
    pub fn requires_only(&self, requirements: &std::collections::BTreeSet<I::ConstantTerm>) -> bool {
        self.entry.iter().all(|term| requirements.contains(term))
    }
}

/// The authority supplying a declared execution promise.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableExecutionOrigin {
    /// The provider checked a Bray body and retained its selected dependencies.
    #[semantic(tag = 1)]
    CheckedBody,
    /// An extern trusted declaration in a trusted module asserts the promise.
    /// Its ABI and caller capabilities remain in the owning callable contract.
    #[semantic(tag = 2)]
    ForeignAssertion,
    /// A trait requirement must be established by its selected implementation.
    #[semantic(tag = 3)]
    Requirement,
    /// A compiler intrinsic whose identity and supported properties are checked by the consumer.
    #[semantic(tag = 4)]
    CompilerIntrinsic,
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

/// One promise and the exact implementation evidence on which it depends.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableExecutionEvidence<I: SemanticIds = SymbolIds> {
    /// The authority that establishes this promise.
    pub origin: CallableExecutionOrigin,
    /// The promise established by this record.
    pub obligation: CallableExecutionObligation<SymbolOrdinal>,
    /// Selected implementation promises, in stable semantic order.
    #[semantic(set)]
    pub dependencies: Arc<[(CallableExecutionTarget<I>, CallableExecutionObligation<SymbolOrdinal>)]>,
}

impl<I: SemanticIds> CallableExecutionEvidence<I> {
    /// Records one promise with a normalized dependency set.
    pub fn new(
        origin: CallableExecutionOrigin,
        obligation: CallableExecutionObligation<SymbolOrdinal>,
        dependencies: impl IntoIterator<
            Item = (CallableExecutionTarget<I>, CallableExecutionObligation<SymbolOrdinal>),
        >,
    ) -> Self {
        Self {
            origin,
            obligation,
            dependencies: sorted_unique_shared_slice(dependencies),
        }
    }
}

/// Portable declaration domains and their separately validated implementation evidence.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableExecutionContract<I: SemanticIds = SymbolIds> {
    /// Declared input domains, including their completion predicates.
    pub domains: Arc<[CallableExecutionDomain<I>]>,
    /// Evidence supplied for the declared promises.
    pub evidence: Arc<[CallableExecutionEvidence<I>]>,
}

impl<I: SemanticIds> Default for CallableExecutionContract<I> {
    fn default() -> Self {
        Self {
            domains: Arc::from([]),
            evidence: Arc::from([]),
        }
    }
}
