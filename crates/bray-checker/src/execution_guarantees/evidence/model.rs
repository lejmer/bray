use std::sync::Arc;

use bray_symbols::DependencyFailureKind;

use super::super::ExecutionCondition as Condition;

/// One portable failure row bound to the invocation that can actually produce it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ExecutionFailureRow {
    pub(crate) index: usize,
    pub(super) kind: Option<DependencyFailureKind>,
    pub(crate) guard: Option<Condition>,
}

/// Values captured at a selected call's entry, before callee mutation can occur.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExecutionCallEvidence {
    /// Portable failure rows admitted against the same evaluated entry arguments.
    pub(crate) failure_rows: Option<Arc<[ExecutionFailureRow]>>,
    pub(crate) implementation_witnesses: Arc<[bray_symbols::ImplementationInstanceId]>,
    /// Existing witnesses with their support at this value's admission.
    pub(crate) witness_inputs: std::collections::BTreeMap<Condition, Arc<super::super::ExecutionWitness>>,
    /// Allocations supported by those same admitted carriers.
    pub(crate) witness_allocations: std::collections::BTreeMap<Condition, Condition>,
    /// Existing complete values selected by checked moves out of borrowed slots.
    /// The transfer's input term identifies the original admission at completion.
    pub(crate) extracted_values: std::collections::BTreeMap<bray_symbols::ConstantTermId, Condition>,
    /// Noncopying owned inputs, in receiver-first checked signature order.
    pub(crate) owned_inputs: Arc<[bray_symbols::SymbolOrdinal]>,
    /// Planned access authority for each evaluated outer borrow input.
    pub(crate) input_borrow_kinds: std::collections::BTreeMap<bray_symbols::SymbolOrdinal, bray_symbols::BorrowKind>,
    /// Declaration aliases mapped to their receiver-first evaluated input.
    pub(crate) input_ordinals: std::collections::BTreeMap<super::super::ValueName, bray_symbols::SymbolOrdinal>,
    /// Reached storage lifetimes retained by the evaluated loan at each ordinal.
    pub(crate) borrow_owners:
        std::collections::BTreeMap<bray_symbols::SymbolOrdinal, Arc<[super::super::ExecutionPlace]>>,
    /// Access dependencies captured before consuming inputs, without owning authority.
    pub(crate) addresses: std::collections::BTreeMap<super::super::ValueName, super::super::AddressDependencies>,
    pub(crate) anonymous_target: Option<bray_bound_tree::BoundUnitKey>,
    pub(crate) trusted_boundary: bool,
    pub(crate) pending_execution: bool,
    /// The reached normal transition left storage observations unchanged.
    pub(crate) storage_unchanged: bool,
    pub(crate) arguments: std::collections::BTreeMap<super::super::ValueName, super::super::ExecutionCondition>,
    pub(crate) assumptions: super::super::ExecutionAssumptions,
    pub(crate) trusted_assumptions: super::super::ExecutionAssumptions,
    /// The types of all these values.
    pub(crate) types: Arc<super::super::solver::ValueTypes>,
}
