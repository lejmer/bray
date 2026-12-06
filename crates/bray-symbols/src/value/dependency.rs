use super::DependencyOwnedResult;
use crate::DependencyStorageEffect;
use std::sync::Arc;

use super::DependencyWitnessCarrier;

use bray_base::{shared_slice, sorted_unique_shared_slice};

use crate::{SemanticIds, SemanticValue, StaticStorageDuration, SymbolIds, SymbolOrdinal};

use super::BorrowKind;

/// A formal source-independent root referenced by a dependency contract.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencySubjectRoot<I: SemanticIds = SymbolIds> {
    /// The callable receiver.
    #[semantic(tag = 1)]
    Receiver,
    /// A callable parameter by stable declaration ordinal.
    #[semantic(tag = 2)]
    Parameter(SymbolOrdinal),
    /// The callable result.
    #[semantic(tag = 3)]
    Result,
    /// Storage owned by the evaluation whose returned contract is being inferred.
    #[semantic(tag = 4)]
    EvaluationStorage,
    /// A scoped declaration capability by stable ordinal.
    #[semantic(tag = 5)]
    ScopedCapability(SymbolOrdinal),
    /// A required selected implementation witness.
    #[semantic(tag = 6)]
    ImplementationWitness(I::ImplementationInstance),
    /// An implementation witness selected when its generic subject becomes concrete.
    #[semantic(tag = 7)]
    ImplementationRequirement(I::ImplementationRequirement),
    /// Declaration-wide region for a product static.
    #[semantic(tag = 8)]
    ProductStatic(I::Symbol<crate::StaticSymbolId>),
    /// Declaration-wide region for a native-thread static.
    #[semantic(tag = 9)]
    ExactThreadStatic(I::Symbol<crate::StaticSymbolId>),
    /// Exact selected storage in the product or thread domain.
    #[semantic(tag = 10)]
    StaticInstance(I::StaticReference, StaticStorageDuration),
}

impl Copy for DependencySubjectRoot {}

impl<I: SemanticIds> DependencySubjectRoot<I> {
    /// Whether this root names a static declaration region or an exact selection.
    pub const fn is_static(&self) -> bool {
        self.static_duration().is_some()
    }

    /// Returns the ownership domain of a static region or selection.
    pub const fn static_duration(&self) -> Option<StaticStorageDuration> {
        match self {
            Self::ProductStatic(_) => Some(StaticStorageDuration::Product),
            Self::ExactThreadStatic(_) => Some(StaticStorageDuration::ExactThread),
            Self::StaticInstance(_, duration) => Some(*duration),
            _ => None,
        }
    }

    /// Position of this formal among the evaluated receiver and arguments.
    pub fn input_ordinal(&self, has_receiver: bool) -> Option<SymbolOrdinal> {
        match self {
            Self::Receiver if has_receiver => Some(SymbolOrdinal::new(0)),
            Self::Parameter(ordinal) => Some(SymbolOrdinal::new(
                ordinal
                    .raw()
                    .checked_add(u32::from(has_receiver))
                    .expect("formal ordinal fits receiver-first order"),
            )),
            _ => None,
        }
    }
}

impl DependencySubjectRoot {
    /// Returns the declaration that can bound this static region.
    pub fn static_declaration(self, values: &crate::SemanticValueStore) -> Option<crate::StaticSymbolId> {
        match self {
            Self::ProductStatic(declaration) | Self::ExactThreadStatic(declaration) => Some(declaration),
            Self::StaticInstance(reference, _) => Some(values.static_reference(reference).template().declaration()),
            _ => None,
        }
    }
}

/// One source-independent projection from a formal dependency subject.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyProjection<I: SemanticIds = SymbolIds> {
    /// A named product field.
    #[semantic(tag = 1)]
    ProductField(I::Symbol<crate::StructFieldSymbolId>),
    /// A tuple element by stable ordinal.
    #[semantic(tag = 2)]
    TupleElement(SymbolOrdinal),
    /// An array or slice element selected by a checked constant term.
    #[semantic(tag = 3)]
    Element(I::ConstantTerm),
    /// A region in an unspecified array or slice element, without an exact address.
    #[semantic(tag = 4)]
    AnyElement,
    /// The value reached through a raw data address. Establishes no access or ownership.
    #[semantic(tag = 5)]
    AddressTarget,
    /// The present value of a nullable subject.
    #[semantic(tag = 6)]
    NullableValue,
    /// A named payload field of one union variant.
    #[semantic(tag = 7)]
    UnionPayloadField {
        /// The variant that declares the field.
        variant: I::Symbol<crate::UnionVariantSymbolId>,
        /// The selected payload field.
        field: I::Symbol<crate::UnionPayloadFieldSymbolId>,
    },
    /// The target owned through an indirection layer.
    #[semantic(tag = 8)]
    OwnedTarget,
    /// Inline protected storage. This projection establishes neither initialization nor access authority.
    #[semantic(tag = 9)]
    UninitPayload,
}

impl Copy for DependencyProjection {}

/// A formal root plus its ordered source-independent projection path.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency, check = is_well_formed)]
pub struct DependencySubject<I: SemanticIds = SymbolIds> {
    root: DependencySubjectRoot<I>,
    projections: Arc<[DependencyProjection<I>]>,
}

impl<I: SemanticIds> DependencySubject<I> {
    /// Creates a formal dependency subject.
    pub fn new(root: DependencySubjectRoot<I>, projections: impl IntoIterator<Item = DependencyProjection<I>>) -> Self {
        Self { root, projections: shared_slice(projections) }
    }

    /// Creates a formal subject without projections.
    pub fn root(root: DependencySubjectRoot<I>) -> Self {
        Self::new(root, [])
    }

    /// Returns the formal root.
    pub fn subject_root(&self) -> DependencySubjectRoot<I> {
        // Compiler roots are `Copy`. Only artifact-local roots own a static reference record.
        self.root.clone()
    }

    /// Returns the ordered projection path.
    pub fn projections(&self) -> &[DependencyProjection<I>] {
        &self.projections
    }

    /// Whether the projections can apply to the root. An implementation requirement names a
    /// selected witness, which has no storage to project.
    pub fn is_well_formed(&self) -> bool {
        !matches!(self.root, DependencySubjectRoot::ImplementationRequirement(_)) || self.projections.is_empty()
    }

    /// Whether the other subject is the same subtree or a descendant with the same formal root.
    pub fn contains(&self, other: &Self) -> bool {
        self.root == other.root && other.projections.starts_with(&self.projections)
    }
}

/// A formal stored-value subtree and terminal borrow layers after its projections.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>))]
#[semantic(family = Dependency)]
pub struct DependencyStoredValuePath<Subject = DependencySubject> {
    subject: Subject,
    dereferences: u32,
}

impl<Subject> DependencyStoredValuePath<Subject> {
    /// Creates a subtree endpoint with its terminal borrow depth.
    pub const fn new(subject: Subject, dereferences: u32) -> Self {
        Self { subject, dereferences }
    }

    /// Returns the formal subject before terminal dereferences.
    pub const fn subject(&self) -> &Subject {
        &self.subject
    }

    /// Returns the number of terminal borrow layers.
    pub const fn dereferences(&self) -> u32 {
        self.dereferences
    }
}

/// Possible input-derived values retained within one normal-output subtree.
/// This describes physical dependencies, not equality or authority.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>))]
#[semantic(family = Dependency)]
pub struct DependencyStoredValue<Subject = DependencySubject> {
    destination: DependencyStoredValuePath<Subject>,
    #[semantic(set)]
    sources: Arc<[DependencyStoredValuePath<Subject>]>,
    complete: bool,
}

impl<Subject: Ord> DependencyStoredValue<Subject> {
    /// Creates a canonical possible-source bound for one output subtree.
    pub fn new(
        destination: DependencyStoredValuePath<Subject>,
        sources: impl IntoIterator<Item = DependencyStoredValuePath<Subject>>,
        complete: bool,
    ) -> Self {
        Self {
            destination,
            sources: sorted_unique_shared_slice(sources),
            complete,
        }
    }
}

impl<Subject: Clone + Ord> DependencyStoredValue<Subject> {
    /// Merges alternative summaries by destination.
    pub fn normalize(values: impl IntoIterator<Item = Self>) -> Arc<[Self]> {
        let mut destinations = std::collections::BTreeMap::<
            DependencyStoredValuePath<Subject>,
            (std::collections::BTreeSet<DependencyStoredValuePath<Subject>>, bool),
        >::new();

        for value in values {
            let entry = destinations
                .entry(value.destination)
                .or_insert_with(|| (Default::default(), true));

            entry.0.extend(value.sources.iter().cloned());
            entry.1 &= value.complete;
        }

        destinations
            .into_iter()
            .map(|(destination, (sources, complete))| Self::new(destination, sources, complete))
            .collect::<Vec<_>>()
            .into()
    }
}

impl<Subject> DependencyStoredValue<Subject> {
    /// Returns the output subtree.
    pub const fn destination(&self) -> &DependencyStoredValuePath<Subject> {
        &self.destination
    }

    /// Returns the possible captured input sources.
    pub fn sources(&self) -> &[DependencyStoredValuePath<Subject>] {
        &self.sources
    }

    /// Whether the listed sources and separate reference relations cover the subtree.
    pub const fn is_complete(&self) -> bool {
        self.complete
    }

    /// Retains known sources when another possible outcome has unknown contents.
    pub fn incomplete(mut self) -> Self {
        self.complete = false;

        self
    }
}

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

impl DependencyContractTemplateData {
    /// Derives the ownership layout before selecting one normal exit.
    pub fn owned_result(&self) -> DependencyOwnedResult {
        super::CapturedValueOutcome::ownership_layout(&self.captured_values)
    }

    /// Guarantees supported by the same returned owner on every normal exit.
    pub fn common_carriers(&self) -> Arc<[DependencyWitnessCarrier]> {
        super::CapturedValueOutcome::common_carriers(&self.captured_values)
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

/// The representation of a checked reference at normal completion.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyReferenceKind {
    /// A language borrow that observes its referent.
    #[semantic(tag = 1)]
    Borrow,
    /// A raw address whose value does not itself observe its referent.
    #[semantic(tag = 2)]
    Address,
}

/// What a checked reference relation establishes about its input.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyReferenceProvenance {
    /// The output has the same address as the selected input.
    #[semantic(tag = 1)]
    Exact,
    /// The output forwards one of the established input origins.
    #[semantic(tag = 2)]
    Alternatives,
    /// The output may reach these input or allocation regions without forwarding address authority.
    #[semantic(tag = 3)]
    InputRegions,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>))]
#[semantic(family = Dependency)]
enum ReferenceSource<Subject> {
    #[semantic(tag = 1)]
    Input(Subject),
    #[semantic(tag = 2)]
    Independent,
    #[semantic(tag = 3)]
    BackingRegion,
    #[semantic(tag = 4)]
    Allocation(Subject),
    #[semantic(tag = 5)]
    Empty,
    #[semantic(tag = 6)]
    NoPayload,
}

/// Checked origin information across one callable's normal completion.
/// An input can identify an address or bound its possible regions. Allocations
/// retain producer identity and independence from pre-existing storage. Other
/// independent origins establish no freshness. None grants access authority.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>, Projection = crate::DependencyProjection<I>))]
#[semantic(family = Dependency, check = is_well_formed)]
pub struct DependencyBorrowRelation<Subject = DependencySubject, Projection = DependencyProjection> {
    source: ReferenceSource<Subject>,
    exit: Subject,
    kind: DependencyReferenceKind,
    target_projections: Arc<[Projection]>,
    dereferences: u32,
    provenance: DependencyReferenceProvenance,
}

impl<Subject, Projection> DependencyBorrowRelation<Subject, Projection> {
    /// Records a complete normal-exit origin bound.
    /// An absent input records a reference's independence from invocation inputs,
    /// without establishing freshness, initialization, lifetime or trusted authority.
    pub fn new(entry: Option<Subject>, exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            provenance: if entry.is_some() {
                DependencyReferenceProvenance::Exact
            } else {
                DependencyReferenceProvenance::Alternatives
            },
            source: entry.map_or(ReferenceSource::Independent, ReferenceSource::Input),
            exit,
            kind,
            target_projections: Arc::from([]),
            dereferences: 0,
        }
    }

    /// Records storage allocated during this invocation. References with the same
    /// allocation subject share one allocation identity, including aliased outputs.
    pub fn new_allocation(allocation: Subject, exit: Subject, kind: DependencyReferenceKind) -> Self {
        assert_eq!(
            kind,
            DependencyReferenceKind::Address,
            "a raw allocation does not establish a borrowed lifetime"
        );

        Self {
            source: ReferenceSource::Allocation(allocation),
            ..Self::new(None, exit, kind)
        }
    }

    /// Records a possible address in owning backing, including backing carried by an input.
    pub fn new_backing_region(exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            source: ReferenceSource::BackingRegion,
            ..Self::new(None, exit, kind)
        }
    }

    /// Whether the output identifies a backing region without an actual address.
    pub const fn is_backing_region(&self) -> bool {
        matches!(self.source, ReferenceSource::BackingRegion)
    }

    /// Records a live reference with a null address.
    pub fn new_empty(exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            source: ReferenceSource::Empty,
            ..Self::new(None, exit, kind)
        }
    }

    /// Whether the producer established that this slot has no reference target.
    pub const fn is_empty_reference(&self) -> bool {
        matches!(self.source, ReferenceSource::Empty)
    }

    /// Records an inactive slot that contributes no reference value.
    pub fn new_no_payload(exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            source: ReferenceSource::NoPayload,
            ..Self::new(None, exit, kind)
        }
    }

    /// Whether the slot contributes no live payload to this normal outcome.
    pub const fn is_no_payload(&self) -> bool {
        matches!(self.source, ReferenceSource::NoPayload)
    }

    /// Retains a complete origin bound without claiming one exact address.
    pub const fn with_exactness(mut self, exact: bool) -> Self {
        assert!(
            !exact || self.entry().is_some(),
            "independent reference origin cannot identify an input address"
        );

        if exact {
            self.provenance = DependencyReferenceProvenance::Exact;
        } else if !matches!(self.provenance, DependencyReferenceProvenance::InputRegions) {
            self.provenance = DependencyReferenceProvenance::Alternatives;
        }

        self
    }

    /// Whether the relation identifies one address on every completing path.
    pub const fn is_exact(&self) -> bool {
        matches!(self.provenance, DependencyReferenceProvenance::Exact)
    }

    /// Records whether the relation forwards a value or only bounds possible reachability.
    pub fn with_provenance(mut self, provenance: DependencyReferenceProvenance) -> Self {
        assert!(
            !(self.is_empty_reference() || self.is_no_payload())
                || provenance == DependencyReferenceProvenance::Alternatives,
            "an empty address or inactive slot has no input provenance"
        );

        assert!(
            provenance != DependencyReferenceProvenance::Exact || self.entry().is_some(),
            "independent reference origin cannot identify an input address"
        );

        self.provenance = provenance;

        self
    }

    /// Whether the relation identifies an address, forwards an origin, or only bounds reachability.
    pub const fn provenance(&self) -> DependencyReferenceProvenance {
        self.provenance
    }

    /// Selects additional nested borrow layers before reading the entry reference.
    pub fn with_dereferences(mut self, count: u32) -> Self {
        assert!(
            count == 0 || self.entry().is_some(),
            "independent reference origin has no input to dereference"
        );

        self.dereferences = count;

        self
    }

    /// Additional borrow layers beyond the reference selected by the entry subject.
    pub const fn dereferences(&self) -> u32 {
        self.dereferences
    }

    /// Projects the reached storage without reading a reference value stored in the selected field.
    pub fn with_target_projections(mut self, projections: impl IntoIterator<Item = Projection>) -> Self {
        self.target_projections = shared_slice(projections);

        assert!(
            self.source_subject().is_some() || self.target_projections.is_empty(),
            "independent reference origin has no input target to project"
        );

        self
    }

    /// Returns the address path relative to the entry reference's target.
    pub fn target_projections(&self) -> &[Projection] {
        &self.target_projections
    }

    /// Returns the reference representation established by dependency inference.
    pub const fn kind(&self) -> DependencyReferenceKind {
        self.kind
    }

    /// Whether the relation satisfies the invariants its constructors assert.
    /// Decoding builds relations field by field and rejects any that fail this check.
    pub fn is_well_formed(&self) -> bool {
        match &self.source {
            ReferenceSource::Input(_) => true,
            ReferenceSource::Allocation(_) => {
                self.provenance != DependencyReferenceProvenance::Exact
                    && self.kind == DependencyReferenceKind::Address
                    && self.dereferences == 0
            }
            ReferenceSource::Independent | ReferenceSource::BackingRegion => {
                self.provenance != DependencyReferenceProvenance::Exact
                    && self.dereferences == 0
                    && self.target_projections.is_empty()
            }
            ReferenceSource::Empty | ReferenceSource::NoPayload => {
                self.provenance == DependencyReferenceProvenance::Alternatives
                    && self.dereferences == 0
                    && self.target_projections.is_empty()
            }
        }
    }

    /// Returns the input origin. Allocations and other independent origins have no input.
    pub const fn entry(&self) -> Option<&Subject> {
        match &self.source {
            ReferenceSource::Input(subject) => Some(subject),
            ReferenceSource::Independent
            | ReferenceSource::BackingRegion
            | ReferenceSource::Allocation(_)
            | ReferenceSource::Empty
            | ReferenceSource::NoPayload => None,
        }
    }

    /// Returns the output subject identifying storage allocated by this invocation.
    pub const fn allocation(&self) -> Option<&Subject> {
        match &self.source {
            ReferenceSource::Allocation(subject) => Some(subject),
            ReferenceSource::Independent
            | ReferenceSource::BackingRegion
            | ReferenceSource::Input(_)
            | ReferenceSource::Empty
            | ReferenceSource::NoPayload => None,
        }
    }

    /// Returns the input or allocation subject carried by this origin.
    pub const fn source_subject(&self) -> Option<&Subject> {
        match &self.source {
            ReferenceSource::Allocation(subject) | ReferenceSource::Input(subject) => Some(subject),
            ReferenceSource::Independent
            | ReferenceSource::BackingRegion
            | ReferenceSource::Empty
            | ReferenceSource::NoPayload => None,
        }
    }

    /// Returns the borrow observed after normal completion.
    pub const fn exit(&self) -> &Subject {
        &self.exit
    }
}

/// A normalized source-independent dependency-contract template.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(family = Dependency, check = envelope_covers_outcomes, finish = refresh_normal_effects)]
pub struct DependencyContractTemplateData<I: SemanticIds = SymbolIds> {
    #[semantic(set)]
    synchronous_cleanup: Arc<[DependencyRequirement<I>]>,
    normal_completion: bool,
    #[semantic(set)]
    requirements: Arc<[DependencyRequirement<I>]>,
    #[semantic(set)]
    failure_outcomes: Option<Arc<[super::FailureOutcome<I>]>>,
    #[semantic(set)]
    captured_values: Arc<[super::NormalOutcome<I>]>,
    effects: super::DependencyEffectOutcomes<super::StorageEffect<I>>,
}

impl<I: SemanticIds> DependencyContractTemplateData<I> {
    /// Records the actual whole-value expression produced by normal completion.
    pub fn with_captured_values(mut self, values: impl IntoIterator<Item = super::NormalOutcome<I>>) -> Self {
        self.captured_values = sorted_unique_shared_slice(values);

        self.refresh_normal_effects()
    }

    /// Returns the whole-value expression, with explicit unknown for lost precision.
    pub fn captured_values(&self) -> &[super::NormalOutcome<I>] {
        &self.captured_values
    }

    /// Shares the normalized outcome rows with a bound invocation.
    pub fn shared_captured_values(&self) -> Arc<[super::NormalOutcome<I>]> {
        Arc::clone(&self.captured_values)
    }

    /// Derives possible stored-value dependencies across normal outcomes.
    pub fn stored_values(&self) -> Arc<[DependencyStoredValue<DependencySubject<I>>]> {
        super::CapturedValueOutcome::stored_dependencies(self.captured_values.iter(), DependencySubject::contains)
    }

    /// Attaches dependencies of reports that can accompany normal completion.
    /// An empty set still records that an independently owned report can be produced.
    pub fn with_completion_reports(mut self, requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        let report = sorted_unique_shared_slice(requirements);

        if self.captured_values.is_empty() {
            self.captured_values = [super::CapturedValueOutcome::new(None, [])
                .with_effects(self.normal_effects().iter().cloned())
                .with_report(Some(report))]
            .into();
        } else {
            self.captured_values = sorted_unique_shared_slice(
                self.captured_values
                    .iter()
                    .cloned()
                    .map(|row| row.with_report(Some(Arc::clone(&report)))),
            );
        }

        self
    }

    /// Returns report dependencies for normal completion, absent when no report is produced.
    pub fn completion_reports(&self) -> Option<Arc<[DependencyRequirement<I>]>> {
        super::CapturedValueOutcome::possible_report(self.captured_values.iter())
    }

    /// Describes a possible report from a callable whose failure prefix is opaque.
    pub fn with_abnormal_reports(self, requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        self.with_failure_outcomes(Some([super::CapturedFailureOutcome {
            kind: None,
            guard: None,
            report: Some(sorted_unique_shared_slice(requirements)),
            effects: None,
            cell_changes: None,
            writes: Arc::new([]),
            references: Arc::new([]),
            stored_values: Arc::new([]),
        }]))
    }

    /// Records checked failure prefixes. An empty list proves no abnormal exit.
    pub fn with_failure_outcomes(
        mut self,
        outcomes: Option<impl IntoIterator<Item = super::FailureOutcome<I>>>,
    ) -> Self {
        self.failure_outcomes = outcomes.map(sorted_unique_shared_slice);

        self.refresh_normal_effects()
    }

    /// Returns reached failure rows, absent when the body's failure path is opaque.
    pub fn failure_outcomes(&self) -> Option<&[super::FailureOutcome<I>]> {
        self.failure_outcomes.as_deref()
    }

    /// Derives possible report dependencies across failure outcomes.
    pub fn abnormal_reports(&self) -> Option<Arc<[DependencyRequirement<I>]>> {
        let mut reports = self.failure_outcomes.as_deref()?.iter().filter_map(|row| row.report.as_ref());
        let first = reports.next()?;

        Some(sorted_unique_shared_slice(
            first.iter().chain(reports.flat_map(|report| report.iter())).cloned(),
        ))
    }

    /// Removes implicit report outputs consumed by a native ABI boundary.
    /// Explicit value dependencies, reference relations and effects remain unchanged.
    pub fn without_reports(mut self) -> Self {
        if self.captured_values.iter().any(|row| row.report.is_some()) {
            self.captured_values =
                sorted_unique_shared_slice(self.captured_values.iter().cloned().map(|row| row.with_report(None)));
        }

        let failures = self.failure_outcomes.as_deref().map(|rows| {
            rows.iter()
                .cloned()
                .map(|row| super::CapturedFailureOutcome { report: None, ..row })
                .collect::<Vec<_>>()
        });

        self.with_failure_outcomes(failures)
    }

    /// Transforms requirements in every output while preserving report presence.
    pub fn try_map_requirements<E>(
        &self,
        mut map: impl FnMut(DependencyCallOutput, &[DependencyRequirement<I>]) -> Result<Vec<DependencyRequirement<I>>, E>,
    ) -> Result<Self, E> {
        let mut result = self.with_requirements(map(DependencyCallOutput::Value, self.requirements())?);

        if self
            .captured_values
            .iter()
            .any(|row| row.report.is_some() || !row.report_payloads.is_empty())
        {
            let rows = self
                .captured_values
                .iter()
                .cloned()
                .map(|row| {
                    let report = row
                        .report
                        .as_deref()
                        .map(|requirements| {
                            map(DependencyCallOutput::CompletionReport, requirements).map(sorted_unique_shared_slice)
                        })
                        .transpose()?;

                    let payloads = row
                        .report_payloads
                        .iter()
                        .map(|payload| {
                            Ok(super::CapturedReportPayload {
                                destination: payload.destination.clone(),
                                requirements: sorted_unique_shared_slice(map(
                                    DependencyCallOutput::Value,
                                    &payload.requirements,
                                )?),
                                complete: payload.complete,
                            })
                        })
                        .collect::<Result<Vec<_>, E>>()?;

                    Ok(row.with_report(report).with_report_payloads(payloads))
                })
                .collect::<Result<Vec<_>, E>>()?;

            result = result.with_captured_values(rows);
        }

        if let Some(rows) = self.failure_outcomes() {
            let rows = rows
                .iter()
                .cloned()
                .map(|row| {
                    let report = row
                        .report
                        .as_deref()
                        .map(|requirements| {
                            map(DependencyCallOutput::AbnormalReport, requirements).map(sorted_unique_shared_slice)
                        })
                        .transpose()?;

                    Ok(super::CapturedFailureOutcome { report, ..row })
                })
                .collect::<Result<Vec<_>, E>>()?;

            result = result.with_failure_outcomes(Some(rows));
        }

        result =
            result.with_synchronous_cleanup(map(DependencyCallOutput::SynchronousCleanup, self.synchronous_cleanup())?);

        Ok(result)
    }

    /// Replaces each effect on every completion channel and outcome row by its resolution.
    pub fn try_flat_map_effects<E>(
        &self,
        mut map: impl FnMut(&super::StorageEffect<I>) -> Result<Vec<super::StorageEffect<I>>, E>,
    ) -> Result<Self, E> {
        let mut flat_map = |effects: &[super::StorageEffect<I>]| -> Result<Vec<_>, E> {
            let mut mapped = Vec::with_capacity(effects.len());

            for effect in effects {
                mapped.extend(map(effect)?);
            }

            Ok(mapped)
        };

        let captured_values = self
            .captured_values
            .iter()
            .map(|row| Ok(row.clone().with_effects(flat_map(&row.effects)?)))
            .collect::<Result<Vec<_>, E>>()?;

        let failure_outcomes = self
            .failure_outcomes
            .as_deref()
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        Ok(super::CapturedFailureOutcome {
                            effects: row
                                .effects
                                .as_deref()
                                .map(&mut flat_map)
                                .transpose()?
                                .map(sorted_unique_shared_slice),
                            ..row.clone()
                        })
                    })
                    .collect::<Result<Vec<_>, E>>()
            })
            .transpose()?;

        let effects = self.effects.try_flat_map(|effect| flat_map(std::slice::from_ref(effect)))?;

        Ok(Self {
            requirements: Arc::clone(&self.requirements),
            failure_outcomes: failure_outcomes.map(sorted_unique_shared_slice),
            captured_values: sorted_unique_shared_slice(captured_values),
            effects,
            synchronous_cleanup: Arc::clone(&self.synchronous_cleanup),
            normal_completion: self.normal_completion,
        })
    }

    /// Enumerates the lifetime requirements of the result and of every report.
    pub fn lifetime_requirements(&self) -> impl Iterator<Item = &DependencyRequirement<I>> {
        self.requirements
            .iter()
            .chain(
                self.captured_values
                    .iter()
                    .flat_map(|row| row.report.iter().flat_map(|requirements| requirements.iter())),
            )
            .chain(
                self.captured_values
                    .iter()
                    .flat_map(|row| row.report_payloads.iter())
                    .flat_map(|payload| payload.requirements.iter()),
            )
            .chain(
                self.failure_outcomes()
                    .into_iter()
                    .flatten()
                    .filter_map(|row| row.report.as_deref())
                    .flatten(),
            )
    }

    /// Enumerates paths needed to prepare references, effects and stored-value bounds.
    /// A stored-value path does not itself establish reference authority.
    pub fn reference_subjects(&self) -> impl Iterator<Item = &DependencySubject<I>> {
        let storage_rows = self
            .captured_values()
            .iter()
            .map(|row| (row.references.as_ref(), row.stored_values.as_ref()))
            .chain(
                self.failure_outcomes()
                    .into_iter()
                    .flatten()
                    .map(|row| (row.references.as_ref(), row.stored_values.as_ref())),
            );

        storage_rows
            .clone()
            .flat_map(|(references, _)| references)
            .flat_map(|relation| relation.source_subject().into_iter().chain(std::iter::once(relation.exit())))
            .chain(
                self.effects()
                    .iter()
                    .chain(self.cell_changes())
                    .flat_map(DependencyStorageEffect::subjects),
            )
            .chain(storage_rows.flat_map(|(_, stored)| stored).flat_map(|stored| {
                std::iter::once(stored.destination().subject())
                    .chain(stored.sources().iter().map(DependencyStoredValuePath::subject))
            }))
            .chain(self.captured_values().iter().flat_map(|outcome| {
                outcome
                    .bindings
                    .iter()
                    .map(|(subject, _)| subject)
                    .chain(outcome.inactive_payloads.iter())
            }))
            .chain(
                self.failure_outcomes()
                    .into_iter()
                    .flatten()
                    .flat_map(|row| row.writes.iter().map(|(subject, _)| subject)),
            )
            .chain(
                self.captured_values()
                    .iter()
                    .flat_map(|row| row.report_payloads.iter())
                    .map(|payload| &payload.destination),
            )
            .chain(
                self.captured_values()
                    .iter()
                    .flat_map(|row| row.carriers.iter())
                    .filter_map(DependencyWitnessCarrier::support)
                    .flat_map(super::DependencyWitnessSupport::owner_subjects),
            )
    }

    /// Visits the exact cell changes present in a guarded normal or abnormal outcome.
    pub fn cell_changes(&self) -> impl Iterator<Item = &super::StorageEffect<I>> {
        self.captured_values()
            .iter()
            .flat_map(|row| row.cell_changes.as_deref().into_iter().flatten())
            .chain(
                self.failure_outcomes()
                    .into_iter()
                    .flatten()
                    .flat_map(|row| row.cell_changes.as_deref().into_iter().flatten()),
            )
    }

    /// Visits the declared subjects of phase requirements, including their guards.
    pub fn requirement_subjects(&self) -> impl Iterator<Item = &DependencySubject<I>> {
        let mut pending = self.requirements().iter().rev().collect::<Vec<_>>();

        std::iter::from_fn(move || {
            loop {
                match pending.pop()? {
                    DependencyRequirement::Direct { subject, .. } => return Some(subject),
                    DependencyRequirement::Guarded(guarded) => {
                        pending.extend(guarded.requirements().iter().rev());

                        return Some(guarded.guard().subject());
                    }
                    DependencyRequirement::SynchronousCleanup(_)
                    | DependencyRequirement::SynchronousInputCleanup { .. }
                    | DependencyRequirement::FinalizerBodyCleanup(_)
                    | DependencyRequirement::CleanupDependencies { .. }
                    | DependencyRequirement::DefaultCleanup { .. }
                    | DependencyRequirement::FixedPoint { .. }
                    | DependencyRequirement::Variable { .. }
                    | DependencyRequirement::ResultCall { .. } => {}
                }
            }
        })
    }

    /// Returns requirements for one selected output.
    /// Absence and an independent report both have no lifetime requirements.
    pub fn output_requirements(&self, output: DependencyCallOutput) -> Arc<[DependencyRequirement<I>]> {
        match output {
            DependencyCallOutput::Value => Arc::clone(&self.requirements),
            DependencyCallOutput::CompletionReport => self.completion_reports().unwrap_or_default(),
            DependencyCallOutput::AbnormalReport => self.abnormal_reports().unwrap_or_default(),
            DependencyCallOutput::SynchronousCleanup => Arc::clone(&self.synchronous_cleanup),
        }
    }

    /// Creates a template after deterministic sorting and deduplication.
    pub fn new(requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        Self {
            requirements: sorted_unique_shared_slice(requirements),
            failure_outcomes: None,
            captured_values: Arc::new([]),
            effects: super::DependencyEffectOutcomes::new(DependencyStorageEffect::opaque_call()),
            synchronous_cleanup: Arc::new([]),
            normal_completion: true,
        }
    }

    /// Replaces requirements while retaining the checked reference, effect and completion summary.
    pub fn with_requirements(&self, requirements: impl IntoIterator<Item = DependencyRequirement<I>>) -> Self {
        Self {
            requirements: sorted_unique_shared_slice(requirements),
            failure_outcomes: self.failure_outcomes.as_ref().map(Arc::clone),
            // Transformations own a new contract while retaining the immutable checked summary.
            captured_values: Arc::clone(&self.captured_values),
            effects: self.effects.clone(),
            synchronous_cleanup: Arc::clone(&self.synchronous_cleanup),
            normal_completion: self.normal_completion,
        }
    }

    /// Records whether the checked body can produce a normal result.
    pub fn with_normal_completion(mut self, possible: bool) -> Self {
        self.normal_completion = possible;

        self.refresh_normal_effects()
    }

    /// False proves that execution has no normal result. Unknown callees default to true.
    pub const fn normal_completion(&self) -> bool {
        self.normal_completion
    }

    /// Restores the canonical form after a mapping that can merge distinct values, such as a
    /// substitution.
    pub fn canonical(self) -> Self {
        let values = self.captured_values.iter().cloned().map(super::CapturedValueOutcome::canonical);
        let captured_values = sorted_unique_shared_slice(values);

        let failure_outcomes = self
            .failure_outcomes
            .as_deref()
            .map(|rows| sorted_unique_shared_slice(rows.iter().cloned().map(super::CapturedFailureOutcome::canonical)));

        let possible = self.effects().iter().cloned().collect::<Vec<_>>();

        Self { captured_values, failure_outcomes, ..self }.with_possible_effects(possible)
    }

    /// Whether the possible effects already include the effects of every outcome.
    fn envelope_covers_outcomes(&self) -> bool {
        self.clone().refresh_normal_effects().effects() == self.effects()
    }

    /// Derives the effects of each completion channel from the outcomes.
    fn refresh_normal_effects(mut self) -> Self {
        let mut effects = self.effects.with_unselected_outcomes();

        if !self.normal_completion {
            effects = effects.with_normal([]);
        } else if !self.captured_values.is_empty() {
            effects = effects.with_normal(self.captured_values.iter().flat_map(|row| row.effects.iter().cloned()));
        }

        if let Some(rows) = self.failure_outcomes()
            && rows.iter().all(|row| row.effects.is_some())
        {
            effects = effects.with_abnormal(rows.iter().filter_map(|row| row.effects.as_deref()).flatten().cloned());
        }

        self.effects = effects;

        self
    }

    /// Whether normal return preserves storage, independently of input ownership transfers.
    pub fn preserves_storage_on_normal_return(&self) -> bool {
        self.effects.preserves_storage_on_normal_return()
    }

    /// Derives established origins before selecting a normal outcome.
    pub fn borrows(&self) -> Arc<[DependencyBorrowRelation<DependencySubject<I>, DependencyProjection<I>>]> {
        super::CapturedValueOutcome::reference_origins(self.captured_values.iter(), DependencySubject::contains)
    }

    /// Attaches the conservative transition envelope, retaining every normal row.
    pub fn with_possible_effects(mut self, effects: impl IntoIterator<Item = super::StorageEffect<I>>) -> Self {
        self.effects =
            super::DependencyEffectOutcomes::new(DependencyStorageEffect::normalize(effects).iter().cloned());

        self.refresh_normal_effects()
    }

    /// Records remaining cleanup that must be admissible in a synchronous callee.
    /// These obligations survive forwarding through asynchronous callers.
    pub fn with_synchronous_cleanup(
        mut self,
        requirements: impl IntoIterator<Item = DependencyRequirement<I>>,
    ) -> Self {
        self.synchronous_cleanup = sorted_unique_shared_slice(requirements);

        self
    }

    /// Returns cleanup obligations to discharge after generic substitution.
    pub fn synchronous_cleanup(&self) -> &[DependencyRequirement<I>] {
        &self.synchronous_cleanup
    }

    /// Returns possible mutations. An empty slice proves storage is unchanged.
    pub fn effects(&self) -> &[super::StorageEffect<I>] {
        self.effects.possible()
    }

    /// Returns possible transitions on normal completion.
    pub fn normal_effects(&self) -> &[super::StorageEffect<I>] {
        self.effects.normal()
    }

    /// Returns the connected effect contract for every completion boundary.
    pub const fn effect_outcomes(&self) -> &super::DependencyEffectOutcomes<super::StorageEffect<I>> {
        &self.effects
    }

    /// Returns the normalized requirements.
    pub fn requirements(&self) -> &[DependencyRequirement<I>] {
        &self.requirements
    }
}

#[cfg(test)]
mod tests {
    use crate::SymbolOrdinal;

    use super::{
        DependencyContractTemplateData, DependencyRequirement, DependencyRequirementKind, DependencySubject,
        DependencySubjectRoot,
    };

    #[test]
    fn borrow_relations_accept_only_constructible_origin_flags() {
        use super::{
            DependencyBorrowRelation, DependencyReferenceKind as Kind, DependencyReferenceProvenance as Provenance,
            ReferenceSource,
        };

        let subject = || DependencySubject::root(DependencySubjectRoot::Result);

        let relation = |source, kind, provenance, dereferences, projected: bool| DependencyBorrowRelation::<
            DependencySubject,
            super::DependencyProjection,
        > {
            source,
            exit: subject(),
            kind,
            target_projections: if projected {
                [super::DependencyProjection::AnyElement].into()
            } else {
                [].into()
            },
            dereferences,
            provenance,
        };

        assert!(relation(ReferenceSource::Input(subject()), Kind::Borrow, Provenance::Exact, 2, true).is_well_formed());

        assert!(
            relation(
                ReferenceSource::Allocation(subject()),
                Kind::Address,
                Provenance::InputRegions,
                0,
                true
            )
            .is_well_formed()
        );

        assert!(
            relation(ReferenceSource::Independent, Kind::Borrow, Provenance::InputRegions, 0, false).is_well_formed()
        );

        assert!(relation(ReferenceSource::Empty, Kind::Address, Provenance::Alternatives, 0, false).is_well_formed());

        for invalid in [
            relation(
                ReferenceSource::Allocation(subject()),
                Kind::Borrow,
                Provenance::Alternatives,
                0,
                false,
            ),
            relation(
                ReferenceSource::Allocation(subject()),
                Kind::Address,
                Provenance::Exact,
                0,
                false,
            ),
            relation(
                ReferenceSource::Allocation(subject()),
                Kind::Address,
                Provenance::Alternatives,
                1,
                false,
            ),
            relation(ReferenceSource::Independent, Kind::Borrow, Provenance::Exact, 0, false),
            relation(ReferenceSource::BackingRegion, Kind::Borrow, Provenance::Alternatives, 1, false),
            relation(ReferenceSource::BackingRegion, Kind::Borrow, Provenance::Alternatives, 0, true),
            relation(ReferenceSource::Empty, Kind::Address, Provenance::InputRegions, 0, false),
            relation(ReferenceSource::NoPayload, Kind::Borrow, Provenance::Exact, 0, false),
            relation(ReferenceSource::NoPayload, Kind::Borrow, Provenance::Alternatives, 0, true),
        ] {
            assert!(!invalid.is_well_formed(), "{invalid:?}");
        }
    }

    #[test]
    fn output_mapping_preserves_absence_and_normalizes_every_owned_output() {
        let input: DependencyRequirement = DependencyRequirement::direct(
            DependencySubject::root(DependencySubjectRoot::Receiver),
            DependencyRequirementKind::StorageAlive,
        );

        let template = DependencyContractTemplateData::new([])
            .with_completion_reports([input.clone()])
            .with_abnormal_reports([]);

        let mapped = template
            .try_map_requirements::<std::convert::Infallible>(|_, requirements| {
                Ok(requirements.iter().chain(requirements).cloned().collect())
            })
            .expect("fixture map requirements must succeed");

        assert_eq!(mapped, template);
        assert_eq!(mapped.lifetime_requirements().collect::<Vec<_>>(), [&input]);

        assert_ne!(
            <DependencyContractTemplateData>::new([]),
            DependencyContractTemplateData::new([]).with_completion_reports([])
        );

        assert!(
            <DependencyContractTemplateData>::new([])
                .try_map_requirements::<()>(|_, _| Ok(Vec::new()))
                .expect("fixture map requirements must succeed")
                .completion_reports()
                .is_none()
        );
    }

    #[test]
    fn dependency_templates_are_normalized() {
        let subject: DependencySubject =
            DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)));

        let requirement = DependencyRequirement::direct(subject, DependencyRequirementKind::StorageAlive);

        let template = DependencyContractTemplateData::new([requirement.clone(), requirement.clone()]);

        assert_eq!(template.requirements(), &[requirement]);
    }
    #[test]
    fn replacing_requirements_retains_the_checked_summary() {
        let subject: DependencySubject = DependencySubject::root(DependencySubjectRoot::Receiver);

        let relation = crate::DependencyBorrowRelation::new(
            Some(subject.clone()),
            DependencySubject::root(DependencySubjectRoot::Result),
            crate::DependencyReferenceKind::Borrow,
        );

        let write = crate::DependencyStorageEffect::Direct {
            addressed: true,
            subject: subject.clone(),
            kind: crate::DependencyMutationKind::Write,
            access_type: None,
        };

        let template = DependencyContractTemplateData::new([])
            .with_possible_effects([write.clone()])
            .with_captured_values([crate::CapturedValueOutcome::new(None, [])
                .with_effects([write])
                .with_storage([relation], [])])
            .with_completion_reports([])
            .with_abnormal_reports([DependencyRequirement::direct(
                subject.clone(),
                DependencyRequirementKind::StorageAlive,
            )]);

        let requirement = DependencyRequirement::direct(subject, DependencyRequirementKind::StorageAlive);

        let changed = template.with_requirements([requirement.clone(), requirement.clone()]);

        assert_eq!(changed.requirements(), &[requirement]);
        assert_eq!(changed.borrows(), template.borrows());
        assert_eq!(changed.effects(), template.effects());
        assert_eq!(changed.completion_reports().as_deref(), Some([].as_slice()));
        assert_eq!(changed.abnormal_reports(), template.abnormal_reports());
        assert!(changed.normal_completion());
        assert!(template.requirements().is_empty());
    }
}
