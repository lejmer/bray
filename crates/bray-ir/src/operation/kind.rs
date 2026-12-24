use std::sync::Arc;

use bray_bound_tree::{PatternProjection, SelectedConversion};
use bray_symbols::{BorrowKind, TypeId};

use super::construction::{MirAggregate, MirConstruction};
use super::host::MirHostOperation;
use super::intrinsic::{MirMemoryOperation, MirOperationContract, MirTextOperation};
use super::operator::{MirBinaryOperator, MirNumericConversionKind, MirUnaryOperator};
use super::task::{MirAsyncOperation, MirFrameInitializer};
use crate::{
    MirAnonymousCallableReference, MirCall, MirCallArgument, MirCallableSelection, MirCleanupPhase, MirNullableQuery,
    MirOperand, MirOperationId, MirPlace, MirRuntimeReference, MirSourceAnchor, MirValueId,
};

/// The checked semantic role of one store operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirStoreKind {
    /// Initialize storage that does not currently contain a live value.
    Initialize,
    /// Assign to storage using the checked replacement semantics.
    Assign,
}

/// The checked source of one panic report.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirPanicCause {
    /// An explicit `panic` message.
    Message(MirOperand),
    /// A failed assertion with an optional evaluated message.
    Assertion(Option<MirOperand>),
    /// An explicit test failure with its evaluated message.
    ExplicitTestFailure(MirOperand),
    /// A requested allocation layout cannot fit the target's address size.
    MemoryLayoutSizeOverflow,
    /// A requested allocation layout requires unsupported alignment.
    MemoryLayoutUnsupportedAlignment,
}

/// Local cleanup obligations secured by one outgoing reservation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirOutgoingOwner {
    /// Concrete backing selected by an evaluated asynchronous callable value.
    FrameFactory(MirOperand),
    /// The selected lifecycle actions of a concrete value.
    Value(TypeId),
    /// The lifecycle actions of a value and of everything that a value of its type can contain, in every variant of a
    /// union. It crosses a foreign boundary as a whole.
    Contents(TypeId),
    /// The lifecycle actions of a value and of what it contains now. Expansion reads the active variants.
    Held(MirOperand),
    /// What `Contents` has beyond `Held` for a value. Expansion reads the active variants.
    Unused(MirOperand),
    /// One concrete invocation, independent of represented child obligations.
    Invocation {
        /// Complete checked direct selection, including trait dispatch and witnesses.
        selection: crate::MirCallableSelection,
        /// Immediate result or inactive asynchronous frame.
        result: bray_bound_tree::BoundCallResult,
    },
}

impl MirOutgoingOwner {
    /// Returns the evaluated operand that selects the obligations, if one does.
    pub const fn operand(&self) -> Option<&MirOperand> {
        match self {
            Self::FrameFactory(operand) | Self::Held(operand) | Self::Unused(operand) => Some(operand),
            Self::Value(_) | Self::Contents(_) | Self::Invocation { .. } => None,
        }
    }

    pub(crate) const fn operand_mut(&mut self) -> Option<&mut MirOperand> {
        match self {
            Self::FrameFactory(operand) | Self::Held(operand) | Self::Unused(operand) => Some(operand),
            Self::Value(_) | Self::Contents(_) | Self::Invocation { .. } => None,
        }
    }
}

/// One explicit MIR operation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirOperationKind {
    /// Attach an owned incident report to a retained report in place.
    SuppressReport {
        /// Retained report that receives the incident. It may be empty.
        report: MirPlace,
        /// Disjoint incident report, which becomes empty.
        incident: MirPlace,
        /// Selected private report-suppression ABI role.
        runtime: MirRuntimeReference,
    },
    /// Report an owned panic report that no code can receive and destroy it, which leaves its place empty.
    ReportPanic {
        /// Owned report, which becomes empty.
        report: MirPlace,
        /// Selected private report-consumer ABI role.
        runtime: MirRuntimeReference,
    },
    /// Create a capture-free anonymous callable value for an independently lowered unit.
    AnonymousCallable(MirAnonymousCallableReference),
    /// Materialize the address of one declared callable, or of the function that a trait's implementation has for it.
    DeclaredCallable(Arc<MirCallableSelection>),
    /// Assign an operand into storage.
    Store {
        /// Checked initialization or assignment behavior.
        kind: MirStoreKind,
        /// Destination storage place.
        destination: MirPlace,
        /// Value being stored.
        value: MirOperand,
    },
    /// Borrow a storage place. The place can be the target of a box of a trait view, which the box reaches through the
    /// storage policy that it hides.
    Borrow {
        /// Checked borrow category.
        kind: BorrowKind,
        /// Borrowed place.
        place: MirPlace,
    },
    /// Read how many elements the slice at a place has.
    SliceLength(MirPlace),
    /// Erase a checked concrete borrow or box while retaining its selected implementation table.
    TraitView {
        /// Borrow of the concrete storage with its original authority, or the box of the concrete value.
        operand: MirOperand,
        /// What the view keeps from the box that it takes.
        owner: Option<Arc<crate::MirHiddenOwner>>,
        /// Trait methods followed by parameter providers, with excluded slots left empty.
        entries: Arc<[Option<crate::MirTraitViewEntry>]>,
    },
    /// Resolve a checked view member to an indirect callable and its erased receiver.
    TraitViewMethod {
        /// Shared or mutable borrowed view retaining the implementation table, or the hidden value itself when the
        /// method consumes it. The value then leaves its owner, and the erased receiver says where it lies.
        operand: MirOperand,
        /// Declaration-order slot of the selected trait member.
        slot: bray_symbols::SymbolOrdinal,
    },
    /// Apply a typed unary operator.
    Unary {
        /// Selected operator.
        operator: MirUnaryOperator,
        /// Input value.
        operand: MirOperand,
    },
    /// Apply a typed binary operator.
    Binary {
        /// Selected operator.
        operator: MirBinaryOperator,
        /// Left input.
        left: MirOperand,
        /// Right input.
        right: MirOperand,
    },
    /// Construct a tuple, fixed-array, or range value.
    Aggregate(MirAggregate),
    /// Construct a declared or compiler-known value.
    Construct(MirConstruction),
    /// Apply a checked semantic conversion.
    Convert {
        /// Input value.
        operand: MirOperand,
        /// Exact checked conversion plan.
        conversion: SelectedConversion,
    },
    /// Apply an explicit numeric conversion policy.
    NumericConversion {
        /// Selected conversion policy.
        kind: MirNumericConversionKind,
        /// Input value.
        operand: MirOperand,
        /// The contract of the function that the source calls for the conversion, if it calls one.
        contract: Option<MirOperationContract>,
    },
    /// Test one nullable value's state without exposing its payload.
    NullableQuery(MirNullableQuery),
    /// Project one nested subject using an exact checked pattern step.
    PatternProjection {
        /// Parent pattern subject.
        subject: MirOperand,
        /// Exact checked structural projection.
        projection: PatternProjection,
        /// Checked ownership operation used to obtain the projected value.
        operation: bray_bound_tree::PatternOperation,
    },
    /// Invoke an exact callable target.
    ///
    /// The separate payload keeps calls out of ordinary operation slots.
    Call(Box<MirCall>),
    /// Perform one checked compiler-provided memory operation.
    ///
    /// The separate payload keeps assembly descriptors out of ordinary operation slots.
    Memory(Box<MirMemoryOperation>),
    /// Perform one compiler-provided UTF-8 text operation.
    Text(MirTextOperation),
    /// Create an owned panic report from one checked failure cause.
    PanicReport(MirPanicCause),
    /// Admit this owner's local outgoing records before ownership commits.
    AdmitOutgoing {
        /// Owner whose selected local actions determine the requirement.
        owner: MirOutgoingOwner,
        /// Runtime admission boundary.
        runtime: MirRuntimeReference,
    },
    /// Discharge a consumed owner's credits without reclaiming transferred reports.
    DischargeOutgoing {
        /// Owner whose local credits are no longer live.
        owner: MirOutgoingOwner,
        /// Runtime discharge boundary.
        runtime: MirRuntimeReference,
    },
    /// Resolve child runs without finalizing or destroying the retained incident payload.
    Quiesce {
        /// Owner whose current child graph is resolved.
        place: MirPlace,
        /// Enclosing collection, or a collection owned by this call boundary.
        collection: Option<Box<crate::MirCleanupCollection>>,
    },
    /// Resolves buffer contents while retaining the live buffer's local allowance.
    ReleaseBuffer {
        /// Borrowed buffer whose contents and allocation are released.
        place: MirPlace,
        /// Enclosing outcome collection, or one owned by this boundary.
        collection: Option<Box<crate::MirCleanupCollection>>,
        /// The contract of the function whose call this release finishes. A release that the compiler adds itself has
        /// none.
        contract: Option<Box<MirOperationContract>>,
    },
    /// Release an owned indirection's storage after its target has been moved out.
    ///
    /// The target is not cleaned. Only the storage policy's selected release runs.
    ReleaseOwnedStorage {
        /// Owned indirection whose storage is released.
        place: MirPlace,
        /// Enclosing collection, or a collection owned by this call boundary.
        collection: Option<Box<crate::MirCleanupCollection>>,
    },
    /// Destroy a storage place after its value is no longer live.
    Destroy {
        /// Storage whose initialized remainder is destroyed.
        place: MirPlace,
        /// Enclosing collection, or a collection owned by this call boundary.
        collection: Option<Box<crate::MirCleanupCollection>>,
        /// Whether inherited graceful cleanup has been abandoned. None selects ordinary cleanup.
        /// This applies only to the implicit represented tail, not explicit operations or locals.
        abandoned: Option<MirOperand>,
    },
    /// Perform one checked cleanup phase for a storage place.
    Cleanup {
        /// Exact cleanup phase selected by checking.
        phase: MirCleanupPhase,
        /// Storage whose checked cleanup obligation is executed.
        place: MirPlace,
        /// Enclosing collection, or a collection owned by this call boundary.
        collection: Option<Box<crate::MirCleanupCollection>>,
    },
    /// Perform a protected-frame or task operation.
    Async(MirAsyncOperation),
    /// Perform a compiler-generated executable-host operation.
    Host(MirHostOperation),
}

/// One committed operation and its optional result value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MirOperationCommit {
    operation: MirOperationId,
    result: Option<MirValueId>,
}

impl MirOperationCommit {
    pub(crate) const fn new(operation: MirOperationId, result: Option<MirValueId>) -> Self {
        Self { operation, result }
    }

    /// Returns the committed operation ID.
    pub const fn operation(self) -> MirOperationId {
        self.operation
    }

    /// Returns the value produced by the operation, when any.
    pub const fn result(self) -> Option<MirValueId> {
        self.result
    }
}

/// One operation stored in a MIR unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirOperation {
    source: MirSourceAnchor,
    pub(crate) kind: MirOperationKind,
    result: Option<MirValueId>,
}

impl MirOperation {
    pub(crate) const fn new(source: MirSourceAnchor, kind: MirOperationKind, result: Option<MirValueId>) -> Self {
        Self { source, kind, result }
    }

    /// Returns the operation's source provenance.
    pub const fn source(&self) -> &MirSourceAnchor {
        &self.source
    }

    /// Returns the explicit operation payload.
    pub const fn kind(&self) -> &MirOperationKind {
        &self.kind
    }

    /// Returns the value produced by the operation, when any.
    pub const fn result(&self) -> Option<MirValueId> {
        self.result
    }
}

impl MirOperationKind {
    /// Returns the operand that an operation which runs a callable gives for an input of the callable, where a receiver
    /// comes first: an argument of a call, or an operand of an operation that replaces a call.
    pub fn callable_input(&self, position: u32) -> Option<&MirOperand> {
        match self {
            Self::Call(call)
            | Self::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call), ..
            }) => call
                .arguments()
                .iter()
                .find(|argument| call.input_position(argument) == position)
                .map(MirCallArgument::value),
            Self::Memory(memory) if memory.contract().is_some() => memory
                .operands()
                .get(usize::try_from(position).expect("an input position fits")),
            _ => None,
        }
    }

    /// Returns the input retained by the caller until a task admission succeeds.
    /// Rejection leaves that owner available to the checked failure cleanup edge.
    pub fn input_preserved_on_rejection(&self) -> Option<&MirOperand> {
        match self {
            Self::Async(MirAsyncOperation::StartTask { value, .. }) => Some(value),
            Self::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::TaskObservation { task, .. },
                ..
            }) => Some(task),
            _ => None,
        }
    }

    /// Returns the place whose value the failure edges of this operation hand back.
    pub fn returned_input(&self) -> Option<&MirPlace> {
        match self.input_preserved_on_rejection()? {
            MirOperand::Move(place) => Some(place),
            _ => None,
        }
    }

    /// Whether this operation introduces an owning cleanup boundary.
    pub fn owns_cleanup_collection(&self) -> bool {
        match self {
            Self::Quiesce { collection, .. }
            | Self::ReleaseBuffer { collection, .. }
            | Self::ReleaseOwnedStorage { collection, .. }
            | Self::Destroy { collection, .. }
            | Self::Cleanup { collection, .. } => collection.is_none(),
            _ => false,
        }
    }

    /// Returns the enclosing collection borrowed by structural cleanup.
    pub fn cleanup_collection(&self) -> Option<&crate::MirCleanupCollection> {
        match self {
            Self::Quiesce { collection, .. }
            | Self::ReleaseBuffer { collection, .. }
            | Self::ReleaseOwnedStorage { collection, .. }
            | Self::Destroy { collection, .. }
            | Self::Cleanup { collection, .. } => collection.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn cleanup_collection_slot(&mut self) -> Option<&mut Option<Box<crate::MirCleanupCollection>>> {
        match self {
            Self::Quiesce { collection, .. }
            | Self::ReleaseBuffer { collection, .. }
            | Self::ReleaseOwnedStorage { collection, .. }
            | Self::Destroy { collection, .. }
            | Self::Cleanup { collection, .. } => Some(collection),
            _ => None,
        }
    }

    /// Makes a structural cleanup operation borrow an existing collection.
    /// Returns false for source invocations and other operations whose failures need collection.
    pub fn borrow_cleanup_collection(&mut self, collection: &crate::MirCleanupCollection) -> bool {
        let Some(slot) = self.cleanup_collection_slot() else {
            return false;
        };

        // The operation retains the caller's immutable storage paths.
        *slot = Some(Box::new(collection.clone()));

        true
    }
}
