use crate::{DiagnosticConstantOperation, DiagnosticType, DiagnosticTypeArgument};

/// The value operation that cannot preserve a trusted carrier's guarantee.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticWitnessTransferKind {
    /// A stored value would duplicate its authority.
    Copy,
    /// A component would leave its complete authority carrier.
    Separation,
}

/// A rejected witness transfer, retaining the actual carrier and affected guarantee.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticWitnessTransfer {
    /// The operation that loses authority.
    pub kind: DiagnosticWitnessTransferKind,
    /// The complete value that currently carries the guarantee.
    pub carrier: DiagnosticCondition,
    /// The live trusted guarantee that the operation cannot preserve.
    pub guarantee: DiagnosticCondition,
}

/// The boundary that owns a condition which could not be proved.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticContractObligationKind {
    /// A selected call's entry requirement.
    CallRequirement,
    /// An implicitly selected lifecycle entry requirement.
    CleanupRequirement,
    /// A requirement of the declaration that is checked.
    OwnRequirement,
    /// A promise at normal completion.
    Postcondition,
    /// A condition that a type requires of every value.
    TypeRequirement,
    /// A compiler-only execution-context requirement.
    ExecutionRequirement,
    /// That an index selects an element.
    ElementAccess,
}

/// A failed condition with its declaration meaning and actual supplied values.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticContractObligation {
    /// The boundary responsible for this proof.
    pub kind: DiagnosticContractObligationKind,
    /// The original declaration condition.
    pub required: DiagnosticCondition,
    /// The condition after binding the actual arguments.
    pub actual: DiagnosticCondition,
}

/// Source-level condition data, independent of compiler symbols and proof internals.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticCondition {
    /// A source name or exact source expression.
    Source(crate::DiagnosticSnippet),
    /// A named value with its qualified source path.
    Named(Vec<crate::DiagnosticName>),
    /// A scalar literal in source notation.
    Literal(crate::DiagnosticSnippet),
    /// A Boolean value.
    Boolean(bool),
    /// The normal completion value.
    Result,
    /// A positional input whose source spelling is unavailable.
    Argument(u32),
    /// A generic constant whose parameter name is unavailable, by its position among the generic arguments.
    GenericArgument(u32),
    /// A predicate or deterministic function application.
    Application {
        /// The type that a trait's predicate is named on. The path is then the one of the trait's member.
        subject: Option<DiagnosticType>,
        /// Qualified declaration path.
        path: Vec<crate::DiagnosticName>,
        /// Selected generic arguments.
        types: Vec<DiagnosticTypeArgument>,
        /// Supplied argument values.
        arguments: Vec<DiagnosticCondition>,
    },
    /// A built-in operation on other conditions.
    Operation {
        /// The selected operation.
        operation: DiagnosticConstantOperation,
        /// Its ordered operands.
        operands: Vec<DiagnosticCondition>,
    },
    /// One component of a supplied value.
    Projection {
        /// The containing value.
        value: Box<DiagnosticCondition>,
        /// The selected component.
        projection: DiagnosticConditionProjection,
    },
    /// A present nullable value.
    Present(Box<DiagnosticCondition>),
    /// A value for which the proof has no known meaning.
    Unknown,
    /// The absent nullable value.
    Absent,
    /// The unit value.
    Unit,
    /// A string scalar without source escaping applied.
    String(crate::DiagnosticSnippet),
    /// A character scalar without source escaping applied.
    Character(char),
    /// A test of an active union variant.
    VariantTest {
        /// The supplied union value.
        value: Box<DiagnosticCondition>,
        /// The selected variant name.
        variant: crate::DiagnosticName,
    },
    /// A pointer to statically owned storage.
    StaticAddress(Vec<crate::DiagnosticName>),
    /// A pointer that addresses nothing.
    NullPointer,
    /// A condition that holds for every integer from `start` up to, but not including, `end`.
    Every {
        /// Which [`Self::Position`] in the condition is the integer.
        position: u32,
        /// The first integer.
        start: Box<DiagnosticCondition>,
        /// The integer after the last one.
        end: Box<DiagnosticCondition>,
        /// What holds for each integer.
        condition: Box<DiagnosticCondition>,
    },
    /// The integer that the condition of the nearest [`Self::Every`] with this position is about.
    Position(u32),
    /// A subtree omitted by the diagnostic display work bound.
    Elided,
}

/// A component selected by a diagnostic condition.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticConditionProjection {
    /// A declared field.
    Field(crate::DiagnosticName),
    /// A tuple field selected by ordinal.
    TupleElement(u32),
    /// The element of an array or a slice at an index.
    Element(Box<DiagnosticCondition>),
    /// The elements of an array or a slice from a start up to an end.
    Slice {
        /// The index of the first element, unless the slice starts with the sequence.
        start: Option<Box<DiagnosticCondition>>,
        /// The index after the last element, unless the slice ends with the sequence.
        end: Option<Box<DiagnosticCondition>>,
    },
    /// The present nullable payload.
    NullableValue,
}

/// The specific boundary that prevented contract certification.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticExecutionProofFailure {
    /// A checked operation does not establish the requested promise.
    Unproven,
    /// A reachable loop lacks an established termination proof.
    UnboundedLoop,
    /// Nothing gets smaller in calls that lead back to their caller.
    UnboundedRecursion,
    /// A reachable operation can leave through panic.
    Panic,
    /// An index or a range can select elements that a sequence doesn't have.
    MissingElement,
    /// A reachable operation can cancel the current run.
    Cancellation,
    /// A reachable path does not return normally.
    NonReturningPath,
    /// Checked control flow contains recovery.
    Recovery,
    /// An operation changes pre-existing state.
    InputMutation,
    /// A required callable has source-checking errors.
    DependencyErrors,
    /// A dependency has no checked evidence for the requested contract.
    MissingEvidence,
    /// The provided callable contract does not imply a required promise.
    ContractMismatch,
    /// Completion would assume its own unverified promise.
    Circular,
    /// The traversal stopped at its configured proof depth.
    DepthLimit {
        /// Observed dependency depth.
        depth: u64,
        /// Maximum permitted dependency depth.
        limit: u64,
    },
}

/// How a body leaves an owned input that a postcondition mentions.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticOwnedInputChange {
    /// The body writes the input or one of its parts.
    Changed,
    /// The body transfers the input or one of its parts.
    Moved,
}

impl DiagnosticOwnedInputChange {
    /// Returns the stable machine key for this change.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::Moved => "moved",
        }
    }
}

/// A condition that a contract assertion can't check, because a runtime check can't establish it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticUncheckableCondition {
    /// A trusted condition, which needs trusted evidence.
    Trusted,
    /// A condition about which storage values lie in, which the code itself shows.
    Storage,
    /// An execution requirement, which the execution context establishes.
    ExecutionRequirement,
    /// A requirement on every value of a type, which no single call checks.
    TypeRequirement,
}

impl DiagnosticUncheckableCondition {
    /// Returns the stable machine key for this condition.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Storage => "storage",
            Self::ExecutionRequirement => "execution_requirement",
            Self::TypeRequirement => "type_requirement",
        }
    }
}
