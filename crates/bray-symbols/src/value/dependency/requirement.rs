use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};

use crate::{SemanticIds, SemanticValue, SymbolIds, SymbolOrdinal};

use super::super::BorrowKind;

use super::subject::{DependencySubject, DependencySubjectRoot};

/// A portable lifecycle obligation retained by a dependency contract.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum LifecycleObligationKind {
    /// Destruction must remain attached.
    #[semantic(tag = 1)]
    Destruction,
    /// Finalization must remain attached.
    #[semantic(tag = 2)]
    Finalization,
    /// Cancellation must remain attached.
    #[semantic(tag = 3)]
    Cancellation,
    /// Joining must remain attached.
    #[semantic(tag = 4)]
    Joining,
}

/// The exact requirement attached to one formal dependency subject.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyRequirementKind {
    /// The dependencies carried by the value must remain valid after it transfers.
    #[semantic(tag = 1)]
    ValueDependencies,
    /// Reached storage must remain alive.
    #[semantic(tag = 2)]
    StorageAlive,
    /// Reached storage must remain initialized.
    #[semantic(tag = 3)]
    StorageInitialized,
    /// A borrow capability of the exact kind must remain active.
    #[semantic(tag = 4)]
    BorrowCapabilityActive(BorrowKind),
    /// Exclusive mutation authority must remain active.
    #[semantic(tag = 5)]
    ExclusiveMutationAuthority,
    /// A scoped capability must remain live.
    #[semantic(tag = 6)]
    ScopedCapabilityLive,
    /// A lifecycle obligation must remain attached.
    #[semantic(tag = 7)]
    LifecycleObligation(LifecycleObligationKind),
}

/// A semantic condition guarding nested dependency requirements.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyGuard<I: SemanticIds = SymbolIds> {
    /// The nullable subject is present.
    #[semantic(tag = 1)]
    NullablePresent(DependencySubject<I>),
    /// The union subject has the exact active variant.
    #[semantic(tag = 2)]
    ActiveUnionVariant {
        /// The guarded union subject.
        subject: DependencySubject<I>,
        /// The required active variant.
        variant: I::Symbol<crate::UnionVariantSymbolId>,
    },
}

impl<I: SemanticIds> DependencyGuard<I> {
    /// Returns the subject whose state controls this guard.
    pub const fn subject(&self) -> &DependencySubject<I> {
        match self {
            Self::NullablePresent(subject) | Self::ActiveUnionVariant { subject, .. } => subject,
        }
    }
}

/// A normalized guarded set of dependency requirements.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub struct GuardedDependencyRequirement<I: SemanticIds = SymbolIds> {
    guard: DependencyGuard<I>,
    #[semantic(set)]
    requirements: Arc<[DependencyRequirement<I>]>,
}

impl<I: SemanticIds> GuardedDependencyRequirement<I> {
    /// Creates a guarded requirement after deterministic sorting and deduplication.
    pub fn new(guard: DependencyGuard<I>, requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        Self {
            guard,
            requirements: sorted_unique_shared_slice(requirements),
        }
    }

    /// Returns the semantic guard.
    pub const fn guard(&self) -> &DependencyGuard<I> {
        &self.guard
    }

    /// Returns the normalized nested requirements.
    pub fn requirements(&self) -> &[DependencyRequirement<I>] {
        &self.requirements
    }
}

/// A report's dependency with the path condition that holds wherever the report retains it. A dependency without one
/// can be retained on every path to the exit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub struct ReportRequirement<I: SemanticIds = SymbolIds> {
    /// The dependency.
    pub requirement: DependencyRequirement<I>,
    /// Its path condition.
    pub guard: Option<I::ConstantTerm>,
}

impl<I: SemanticIds> ReportRequirement<I> {
    /// A dependency retained on every path.
    pub const fn unconditional(requirement: DependencyRequirement<I>) -> Self {
        Self { requirement, guard: None }
    }

    /// The dependencies of a report, whatever their guards.
    pub fn requirements(report: &[Self]) -> impl Iterator<Item = &DependencyRequirement<I>> {
        report.iter().map(|item| &item.requirement)
    }
}

/// One portable value, report, or cleanup requirement.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency, recursive)]
pub enum DependencyRequirement<I: SemanticIds = SymbolIds> {
    /// The type's remaining cleanup must execute synchronously.
    #[semantic(tag = 1)]
    SynchronousCleanup(I::Ty),
    /// The value supplied at one formal input must end synchronously. A call checks its actual
    /// value, such as an inactive future's captures. Without one, it requires `SynchronousCleanup(ty)`.
    #[semantic(tag = 2)]
    SynchronousInputCleanup {
        /// Formal input carrying the value.
        subject: DependencySubject<I>,
        /// The value's type.
        ty: I::Ty,
    },
    /// A pending finalizer body must satisfy its synchronous callee obligations.
    #[semantic(tag = 3)]
    FinalizerBodyCleanup(I::Ty),
    /// Report dependencies retained only for capture types with cleanup work.
    #[semantic(tag = 4)]
    CleanupDependencies {
        /// The capture type selected by generic specialization.
        ty: I::Ty,
        /// Dependencies carried by a report from that capture's cleanup.
        #[semantic(set)]
        requirements: Arc<[DependencyRequirement<I>]>,
    },
    /// Cleanup performed while evaluating one exact declaration-owned default.
    #[semantic(tag = 5)]
    DefaultCleanup {
        /// The selected parameter or field provider.
        provider: I::Symbol<crate::DefaultValueProvider>,
        /// The enclosing declaration's selected generic arguments.
        substitution: I::Substitution,
        /// The provider's lexical Self context and selected subject, when present.
        contextual_self: Option<(I::Symbol<crate::SelfTypeContext>, I::Ty)>,
    },
    /// Finite equations for dependencies carried around a local control-flow cycle.
    #[semantic(tag = 6)]
    FixedPoint {
        /// Equation values, addressed by variable ordinal.
        #[semantic(set)]
        definitions: Arc<[Arc<[DependencyRequirement<I>]>]>,
        /// Dependencies selected from the equation group.
        #[semantic(set)]
        result: Arc<[DependencyRequirement<I>]>,
    },
    /// A reference to an enclosing finite equation group.
    #[semantic(tag = 7)]
    Variable {
        /// Number of intervening equation groups.
        depth: u32,
        /// Equation ordinal in the selected group.
        ordinal: SymbolOrdinal,
    },
    /// An unconditional requirement on one formal subject.
    #[semantic(tag = 8)]
    Direct {
        /// Formal subject carrying the dependency.
        subject: DependencySubject<I>,
        /// Exact required semantic state.
        kind: DependencyRequirementKind,
    },
    /// Requirements active only while a semantic guard holds.
    #[semantic(tag = 9)]
    Guarded(GuardedDependencyRequirement<I>),
    /// A deferred callable result, optionally awaiting implementation selection.
    #[semantic(tag = 10)]
    ResultCall {
        /// The selected value or owned report output.
        output: DependencyCallOutput,
        /// The declaration and its generic arguments.
        callable: I::CallableInstance,
        /// The subject and trait application selecting an implementation, when needed.
        requirement: Option<I::ImplementationRequirement>,
        /// Dependencies of each actual input in the enclosing contract.
        #[semantic(set)]
        inputs: Arc<[DependencyCallInput<I>]>,
    },
}

/// The output selected from one checked callable summary.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyCallOutput {
    /// The ordinary returned value.
    #[semantic(tag = 1)]
    Value,
    /// Reports accompanying normal completion.
    #[semantic(tag = 2)]
    CompletionReport,
    /// Reports accompanying panic or cancellation.
    #[semantic(tag = 3)]
    AbnormalReport,
    /// Cleanup requirements imposed by synchronous bodies in the selected call graph.
    #[semantic(tag = 4)]
    SynchronousCleanup,
}

/// The storage and value dependencies supplied to one symbolic result call.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub struct DependencyCallInput<I: SemanticIds = SymbolIds> {
    root: DependencySubjectRoot<I>,
    #[semantic(set)]
    values: Arc<[DependencyRequirement<I>]>,
    #[semantic(set)]
    storage: Arc<[DependencyRequirement<I>]>,
}

impl<I: SemanticIds> DependencyCallInput<I> {
    /// Creates an input with independently normalized value and storage requirements.
    pub fn new(
        root: DependencySubjectRoot<I>,
        values: impl IntoIterator<Item = DependencyRequirement<I>>,
        storage: impl IntoIterator<Item = DependencyRequirement<I>>,
    ) -> Self {
        Self {
            root,
            values: sorted_unique_shared_slice(values),
            storage: sorted_unique_shared_slice(storage),
        }
    }

    /// Returns the receiver or parameter being supplied.
    pub fn root(&self) -> DependencySubjectRoot<I> {
        // Compiler roots are `Copy`. Only artifact-local roots own a static reference record.
        self.root.clone()
    }

    /// Returns dependencies carried by the supplied value.
    pub fn values(&self) -> &[DependencyRequirement<I>] {
        &self.values
    }

    /// Returns dependencies keeping the supplied storage alive.
    pub fn storage(&self) -> &[DependencyRequirement<I>] {
        &self.storage
    }
}

impl<I: SemanticIds> DependencyRequirement<I> {
    /// Drops an input subject where no actual value is available, keeping its type obligation.
    pub fn without_input(self) -> Self {
        match self {
            Self::SynchronousInputCleanup { ty, .. } => Self::SynchronousCleanup(ty),
            requirement => requirement,
        }
    }

    /// Retains report dependencies until specialization can discharge trivial captures.
    pub fn cleanup_dependencies(ty: I::Ty, requirements: impl IntoIterator<Item = Self>) -> Self {
        Self::CleanupDependencies {
            ty,
            requirements: sorted_unique_shared_slice(requirements),
        }
    }

    /// Creates a finite group of dependency equations.
    pub fn fixed_point(
        definitions: impl IntoIterator<Item = impl IntoIterator<Item = Self>>,
        result: impl IntoIterator<Item = Self>,
    ) -> Self {
        Self::FixedPoint {
            definitions: shared_slice(definitions.into_iter().map(sorted_unique_shared_slice)),
            result: sorted_unique_shared_slice(result),
        }
    }

    /// Refers to an enclosing dependency equation.
    pub const fn variable(depth: u32, ordinal: SymbolOrdinal) -> Self {
        Self::Variable { depth, ordinal }
    }

    /// Creates a deferred result relation with normalized inputs.
    pub fn result_call(
        callable: I::CallableInstance,
        requirement: Option<I::ImplementationRequirement>,
        inputs: impl IntoIterator<Item = DependencyCallInput<I>>,
        output: DependencyCallOutput,
    ) -> Self {
        Self::ResultCall {
            output,
            callable,
            requirement,
            inputs: sorted_unique_shared_slice(inputs),
        }
    }

    /// Creates an unconditional requirement.
    pub fn direct(subject: DependencySubject<I>, kind: DependencyRequirementKind) -> Self {
        Self::Direct { subject, kind }
    }

    /// Creates normalized guarded requirements.
    pub fn guarded(guard: DependencyGuard<I>, requirements: impl IntoIterator<Item = Self>) -> Self {
        Self::Guarded(GuardedDependencyRequirement::new(guard, requirements))
    }
}
