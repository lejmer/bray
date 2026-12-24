use std::collections::BTreeMap;
use std::sync::Arc;

use bray_base::shared_slice;
use bray_ir::MirPredicateReference;
use bray_symbols::{
    CallableConstness, CallableInstanceData, CallablePhaseBehaviors, ConstantValueId, ImplementationRequirementKey,
    ReceiverMode, SymbolOrdinal,
};

/// A call of a trait member for the type and the trait application that select its implementation.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TraitMemberCall {
    /// The type and the trait application.
    pub dispatch: ImplementationRequirementKey,
    /// The trait member.
    pub member: CallableInstanceData,
}

/// The declaration of each callable that a unit invokes.
pub type InvokedDeclarations = BTreeMap<CallableInstanceData, InvokedDeclaration>;

/// The members of trait refinements that a call of a trait member follows, when there are any.
pub type RestatedMembers = BTreeMap<TraitMemberCall, Vec<TraitMemberCall>>;

/// What the declaration of an invoked callable promises, and the requirements that its callers check.
#[derive(Clone, Debug)]
pub struct InvokedDeclaration {
    constness: CallableConstness,
    behaviors: Arc<CallablePhaseBehaviors>,
    clauses: Arc<[ClauseCheck]>,
    receiver: Option<ReceiverMode>,
}

impl InvokedDeclaration {
    /// Retains the declared behavior, and the checked clauses in declaration order.
    pub fn new(
        constness: CallableConstness,
        behaviors: Arc<CallablePhaseBehaviors>,
        clauses: impl IntoIterator<Item = ClauseCheck>,
        receiver: Option<ReceiverMode>,
    ) -> Self {
        Self {
            constness,
            behaviors,
            clauses: shared_slice(clauses),
            receiver,
        }
    }

    /// Returns whether the callable is `const`.
    pub const fn constness(&self) -> CallableConstness {
        self.constness
    }

    /// Returns the declared behavior of each execution phase.
    pub const fn behaviors(&self) -> &Arc<CallablePhaseBehaviors> {
        &self.behaviors
    }

    /// Returns the runtime clauses in declaration order.
    pub fn clauses(&self) -> &[ClauseCheck] {
        &self.clauses
    }

    /// Returns the declared receiver mode when this callable has a receiver.
    pub const fn receiver(&self) -> Option<ReceiverMode> {
        self.receiver
    }
}

/// The report of each asserted requirement without a message of a callable value, by the
/// callable type and the condition. The report names the condition.
pub type ErasedRequirementReports =
    std::collections::BTreeMap<(bray_symbols::TypeId, bray_symbols::ConstantTermId), ConstantValueId>;

pub(crate) static NO_ERASED_REQUIREMENT_REPORTS: ErasedRequirementReports = std::collections::BTreeMap::new();

/// The checks of the asserted requirements of each built-in operator that a unit applies, by the operator, whether it is
/// unary, and the operand type. Each check reads every operand, in order.
pub type OperatorChecks =
    std::collections::BTreeMap<(bray_bound_tree::BoundOperator, bool, bray_symbols::TypeId), Arc<[EntryCheck]>>;

pub(crate) static NO_OPERATOR_CHECKS: OperatorChecks = std::collections::BTreeMap::new();

/// The strings that failed checks of an index or a slice range report. Each one is the condition that doesn't hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BoundsReports {
    /// An index has no element.
    pub index: ConstantValueId,
    /// A range starts after its end.
    pub start: ConstantValueId,
    /// A range ends after the last element.
    pub end: ConstantValueId,
}

/// A contract entry that a call checks through the clause helper of its callable instance.
/// The helper depends on the instance that the call selects, so the entry names it by ordinal.
#[derive(Clone, Debug)]
pub struct ClauseCheck {
    /// The contract entry ordinal, which selects its clause helper.
    pub ordinal: SymbolOrdinal,
    /// The positions of the inputs that the helper reads, among the receiver and then the
    /// parameters of its callable. The helper takes no other input, so a check never borrows
    /// an input that the entry doesn't read.
    pub inputs: Arc<[usize]>,
    /// The string that a failed check reports: the assertion's message, or otherwise the
    /// condition. A condition without a portable form has none.
    pub message: Option<ConstantValueId>,
}

/// A contract entry that a runtime check evaluates through a predicate helper, either at a call
/// or in the body of its callable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryCheck {
    /// The helper that evaluates the entry.
    pub predicate: MirPredicateReference,
    /// The positions of the inputs that the helper reads, among the receiver and then the
    /// parameters of the callable. The helper takes no other input, so a check never borrows
    /// an input that the entry doesn't read.
    pub inputs: Arc<[usize]>,
    /// Whether the helper reads the result after them.
    pub reads_result: bool,
    /// The string that a failed check reports: the assertion's message, or otherwise the
    /// condition. A guard is never checked, and a condition without a portable form has no
    /// string, so neither has one.
    pub message: Option<ConstantValueId>,
}

/// The asserted postconditions that a callable body doesn't prove, so it checks them at each
/// normal return.
#[derive(Clone, Debug)]
pub struct AssertedPostconditions {
    entries: Arc<[AssertedPostcondition]>,
    receiver: Option<ReceiverMode>,
}

/// One asserted postcondition entry that its callable checks at runtime.
#[derive(Clone, Debug)]
pub struct AssertedPostcondition {
    /// The checked entry.
    pub entry: EntryCheck,
    /// The guard entries of every group that encloses the entry.
    pub guards: Arc<[EntryCheck]>,
    /// Whether the entry comes from the trait member that the callable fulfills, so that its result is the trait
    /// member's.
    pub is_inherited: bool,
}

impl AssertedPostconditions {
    /// Retains each unproven entry in declaration order.
    pub fn new(entries: impl IntoIterator<Item = AssertedPostcondition>, receiver: Option<ReceiverMode>) -> Self {
        let entries = shared_slice(entries);

        assert!(!entries.is_empty(), "asserted postcondition checks retain an unproven entry");

        Self { entries, receiver }
    }

    /// Returns each unproven entry in declaration order.
    pub fn entries(&self) -> &[AssertedPostcondition] {
        &self.entries
    }

    /// Returns the declared receiver mode when this callable has a receiver.
    pub const fn receiver(&self) -> Option<ReceiverMode> {
        self.receiver
    }
}

#[cfg(test)]
pub(crate) static EMPTY_INVOKED_DECLARATIONS: std::collections::BTreeMap<
    bray_symbols::CallableInstanceData,
    InvokedDeclaration,
> = std::collections::BTreeMap::new();
