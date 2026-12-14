//! What a body promises about its execution, and what breaks a promise.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::BoundSourceAnchor;
use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{MirBlockId, MirOperationId, MirPatternPredicate, MirPlace};
use bray_symbols::{CallFacts, CallableInstanceData, ConstantTermId, ExecutionProperty};

use crate::body::dataflow::BodyLocation;

/// A property that the declaration of a body promises for its execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionPromise {
    /// The conditions over the inputs under which the promise holds.
    pub entry: Vec<ConstantTermId>,
    /// The promised property.
    pub property: ExecutionProperty,
    /// What the body may still change outside its own storage.
    pub permitted: PermittedChanges,
}

/// What a body may change outside its own storage while it keeps a promise.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PermittedChanges {
    /// Nothing that its caller can reach.
    Nothing,
    /// What its inputs lead to.
    Inputs,
    /// Anything, because the declaration doesn't limit what it writes.
    Anything,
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

/// Whether the end of a value keeps a property.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndingPromise {
    /// It always does.
    Kept,
    /// It does while a condition holds for the value that ends.
    Guarded(EndingGuard),
    /// Nothing promises that it does.
    Missing,
}

/// The condition over a value under which its end keeps a property.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndingGuard {
    /// The value meets the entry conditions of a domain in which its destructor promises the property.
    Promised(PromisedEntries),
    /// The value matches none of these patterns. What it holds when it does could break the property.
    Unmatched(Vec<MirPatternPredicate>),
}

/// The entry conditions of each domain in which a callable promises a property, over its inputs.
pub type PromisedEntries = Vec<Arc<[ConstantTermId]>>;

/// What is known about the other code that a body runs.
pub struct CalledCode<'body> {
    /// The reservations of cleanup capacity for ends that never need it, and where they go.
    pub needless_admissions: &'body BTreeSet<MirOperationId>,
    /// The operations that end a value and may report something about it.
    pub reporting_ends: &'body BTreeSet<MirOperationId>,
    /// What is known about the default values that the body evaluates.
    pub defaults: &'body BTreeMap<MirOperationId, CallFacts>,
    /// What the declarations that the body calls promise in some domains only.
    pub promised: &'body BTreeMap<(CallableInstanceData, ExecutionProperty), PromisedEntries>,
}

/// Something in a body that breaks a promise, unless the body proves that it never happens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Breach {
    pub(in crate::body) location: BodyLocation,
    pub(in crate::body) property: ExecutionProperty,
    pub(in crate::body) cause: Cause,
    pub(in crate::body) excuse: Excuse,
}

/// A promise that a body doesn't keep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrokenPromise {
    /// The position of the promise.
    pub promise: usize,
    /// The source of what breaks it, in a body that has source.
    pub source: Option<BoundSourceAnchor>,
    /// Why it isn't kept.
    pub cause: Cause,
}

/// What would show that a location keeps a property after all.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::body) enum Excuse {
    /// Control never reaches the location.
    Unreached,
    /// The call there meets the entry conditions of a domain in which its callee promises the property.
    Promised(PromisedEntries),
    /// Each of the values that end there meets its condition.
    Ended(Vec<(MirPlace, EndingGuard)>),
    /// The operands there are in the range that the operation is defined for.
    InRange,
    /// The cycle that starts there ends.
    Ends(Cycle),
}

/// Blocks that control can go around in, with where each leads inside the cycle.
pub(in crate::body) type Cycle = BTreeMap<MirBlockId, Vec<MirBlockId>>;
