//! What a body promises about its execution, and what breaks a promise.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::StorageAccessId;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{MirBlockId, MirOperand, MirOperationId, MirPatternPredicate, MirPlace, MirProjection, MirStorageId};
use bray_symbols::{CallFacts, ConstantTermId, ExecutionProperty};

use crate::flow::dataflow::BodyLocation;
use crate::flow::loans::PlacedStep;
use crate::flow::writes::WriteSet;

/// Something that the declaration of a body promises for its execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionPromise {
    /// The conditions over the inputs under which the promise holds.
    pub entry: Vec<ConstantTermId>,
    /// What is promised.
    pub effect: PromisedEffect,
}

/// Whether some promises limit what a body changes.
pub fn limits_writes(promises: &[ExecutionPromise]) -> bool {
    promises
        .iter()
        .any(|promise| matches!(promise.effect, PromisedEffect::Writes(_)))
}

/// One limit on what an execution does.
///
/// `pure` is two of them: an execution that is confined and changes nothing.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PromisedEffect {
    /// The compiler can evaluate it.
    Constant,
    /// It ends normally.
    Total,
    /// It creates no owner that needs cleanup capacity, which can be missing while the program runs.
    Capacity,
    /// It uses nothing but its inputs and its own storage. What it changes is a limit of its own.
    Confined,
    /// It changes at most this storage, and what it creates itself.
    Writes(WriteSet),
}

impl PromisedEffect {
    /// Returns the limits that a declared property stands for.
    pub fn of(property: ExecutionProperty) -> Vec<Self> {
        let mut effects = Self::apart_from_capacity(property);

        effects.push(Self::Capacity);

        effects
    }

    /// Returns the limits that a property stands for where something else supplies the capacity for the owners that the
    /// execution creates, as a static does for its value.
    pub fn apart_from_capacity(property: ExecutionProperty) -> Vec<Self> {
        match property {
            ExecutionProperty::Pure => vec![Self::Confined, Self::Writes(WriteSet::nothing())],
            ExecutionProperty::Total => vec![Self::Total],
            ExecutionProperty::Confined => vec![Self::Confined],
        }
    }

    /// Returns the property of a callee that keeps the limit in a call, whatever the call gets. Only a `const` callee can
    /// be evaluated, which is no property.
    pub const fn kept_by(&self) -> Option<ExecutionProperty> {
        match self {
            Self::Constant => None,
            Self::Total | Self::Capacity => Some(ExecutionProperty::Total),
            Self::Confined => Some(ExecutionProperty::Confined),
            Self::Writes(_) => Some(ExecutionProperty::Pure),
        }
    }
}

/// What ends a value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ValueEnding {
    /// The whole value ends.
    Whole,
    /// Only its destruction runs, because its finalizer has nothing to do.
    Destruction,
    /// Only its storage is released, because what it owns has ended already.
    Storage,
}

/// Whether the end of a value keeps a limit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndingPromise {
    /// It always does.
    Kept,
    /// It does while a condition holds for the value that ends.
    Guarded(EndingGuard),
    /// Nothing promises that it does.
    Missing,
}

/// The condition over a value under which its end keeps a limit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndingGuard {
    /// The value meets the entry conditions of a domain in which its destructor promises to keep the limit.
    Promised(PromisedEntries),
    /// The part of the value at each path, its fields from the value on, doesn't match the pattern. What the part holds
    /// when it does could break the limit.
    Unmatched(Vec<(Vec<MirProjection>, MirPatternPredicate)>),
}

/// The entry conditions of each domain in which a callable promises a property, over its inputs.
pub type PromisedEntries = Vec<Arc<[ConstantTermId]>>;

/// What is known about the other code that a body runs.
pub struct CalledCode<'body> {
    /// The operations that end a value and may report something about it.
    pub reporting_ends: &'body BTreeSet<MirOperationId>,
    /// What is known about the default values that the body evaluates.
    pub defaults: &'body BTreeMap<MirOperationId, CallFacts>,
    /// What the called declarations promise in some domains only, for each call.
    pub promised: &'body BTreeMap<(MirOperationId, ExecutionProperty), PromisedEntries>,
    /// The calls whose result can hold an owner that needs cleanup capacity.
    pub owner_results: &'body BTreeSet<MirOperationId>,
}

/// Something in a body that breaks a promise, unless the body proves that it never happens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Breach {
    pub(in crate::flow) location: BodyLocation,
    pub(in crate::flow) effect: PromisedEffect,
    pub(in crate::flow) cause: Cause,
    pub(in crate::flow) excuse: Excuse,
}

/// A promise that a body doesn't keep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrokenPromise {
    /// The position of the promise.
    pub promise: usize,
    /// The source of what breaks it, in a body that has source.
    pub source: Option<SyntaxAnchor>,
    /// Why it isn't kept.
    pub cause: Cause,
    /// The asserted requirement of a call, when what breaks the promise is the check of that requirement.
    pub requirement: Option<ConstantTermId>,
    /// The access that may select an element that doesn't exist, when that is what breaks the promise.
    pub element: Option<MissingElement>,
}

/// An access that may select an element that doesn't exist.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MissingElement {
    pub access: StorageAccessId,
    /// How many further elements and ranges the access selects inside this one, as `b` in `grid[a][b]` is inside `a`.
    pub selected_inside: usize,
}

/// What would show that a location keeps a limit after all.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::flow) enum Excuse {
    /// Control never reaches the location.
    Unreached,
    /// The call there meets the entry conditions of a domain in which its callee promises to keep the limit.
    Promised(PromisedEntries),
    /// Each of the values that end there meets its condition.
    Ended(Vec<(MirPlace, EndingGuard)>),
    /// The raw memory that the operation there changes is in the write set.
    InWriteSet,
    /// The places that the location changes are in parts of the inputs that the body's declaration names.
    InWrittenParts(Vec<OpenChange>),
    /// The operands there are in the range that the operation is defined for.
    InRange,
    /// The exact result of the operator there fits the type of its operands.
    Fits,
    /// The cycle that starts there ends.
    Ends(Cycle),
}

/// What a body changes at one point, or through one value that it gives away, when the write set may have it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::flow) struct OpenChange {
    /// The changed places by the loans, when they tell all of them.
    pub(in crate::flow) by_loans: Option<Vec<ChangedPlace>>,
    /// The same places, by the values that lead there.
    pub(in crate::flow) by_terms: Vec<ChangedPlace>,
}

/// A place that a body changes behind a value, itself or through code that it gives the value to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::flow) struct ChangedPlace {
    /// Where the body gives the value away. An awaited call gets its values before it runs.
    pub(in crate::flow) at: BodyLocation,
    /// Where the way to the place starts.
    pub(in crate::flow) from: PlaceStart,
    /// The way from there to the place.
    pub(in crate::flow) path: Box<[MirProjection]>,
    /// The steps from there, when the declaration of the code that gets the value names only some elements. Their indices
    /// have the values from the start of that code.
    pub(in crate::flow) selected: Box<[PlacedStep]>,
    /// Whether everything that the place leads to can change too, and not only the place itself.
    pub(in crate::flow) reaches_further: bool,
}

/// Where the way to a changed place starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::flow) enum PlaceStart {
    /// A value. A reference leads to its target.
    Value(MirOperand),
    /// The storage of an input or a static, when every reference on the way leads where it led when the body started.
    Storage(MirStorageId),
    /// What code reaches in raw memory through a pointer, or through the pointers in a value that a call gets. Trusted
    /// code says where a pointer leads that no term names.
    Memory(MirOperand),
}

/// Blocks that control can go around in, with where each leads inside the cycle.
pub(in crate::flow) type Cycle = BTreeMap<MirBlockId, Vec<MirBlockId>>;
