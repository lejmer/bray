//! Selection of one applicable semantic target from binder-enumerated candidates.
//!
//! Candidate sets include callable overload arms, members, operators, indexing contracts,
//! construction targets, conversions, and implementation witnesses. Selection either retains the
//! exact chosen target or classifies why no unique candidate could be chosen.

mod call;
mod capacity;
mod check;
mod input;
mod iteration;
mod model;
mod operation;
mod order;
mod propagation;

pub(crate) use call::{argument_parameter_indices, viable_candidate_indices};
pub(crate) use check::{failed_operator_note, select_callable, select_iteration_source, select_operation};
pub(crate) use input::{InputMatch, construction_rejects_form, match_input};
pub(crate) use model::CallableSelectionRequest;
pub(in crate::typing::selection) use model::OperationCandidatePlan;
pub use model::{
    CallableCandidate, CallableCandidateState, CandidateSelection, CompilerKnownOperationEvidence,
    ConstructionInputSurface, ImplementationSelectionEvidence, IterationSourceCandidate,
    IterationSourceSelectionRequest, OperationCandidate, OperationCandidateState, OperationSelectionRequest,
    ReceiverCapability, ReceiverSelection, SelectionCallableArgumentRejection, SelectionCandidateKey,
    SelectionCandidateRejectionReason, SelectionCandidateSignature, SelectionConstructionInputRejection,
    SelectionFailure, SelectionFailureCandidate, SelectionInaccessibility, SelectionMissingInput,
    SelectionRejectedCandidate,
};
pub(crate) use operation::{
    OperandLimits, callable_shapes_match, integer_operand_limits, representation_supports_operator,
};
pub use operation::{
    built_in_conversion_plan, built_in_conversion_plan_for_context, built_in_operator_supported,
    callable_contract_conversion_is_valid, callable_contract_note, compiler_known_operation_role,
    composite_conversion_children, construction_input_expectations, integer_input_limits,
    integer_operator_requirements, is_built_in_conversion,
};
pub(crate) use propagation::{select_propagations, tries_operation};
