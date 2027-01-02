//! The flow checker, which checks one MIR body against its declaration.
//!
//! Each body computes its shared facts once, and its flow-sensitive analyses run on one dataflow framework.

mod accesses;
mod apart;
mod callees;
mod cleanup;
mod completion;
mod conflicts;
mod dataflow;
mod dense;
mod derived;
mod diagnostic;
mod domains;
mod elaboration;
mod element_diagnostic;
mod emptied;
mod ended_diagnostic;
mod escapes;
mod facts;
mod filled_arrays;
mod initialization;
mod isolation_diagnostic;
mod known;
mod last_copies;
mod liveness;
mod loans;
mod losses;
mod moves;
mod needs;
mod obligations;
mod operator_diagnostic;
mod operators;
mod part_ends;
mod parts;
mod paths;
mod promises;
mod raw;
mod reached;
mod recursion;
mod repeated;
mod shared;
mod suspension;
mod terminal;
mod terms;
#[cfg(test)]
mod test_support;
mod tested;
mod types;
mod unproven;
mod unread;
mod value_diagnostic;
mod values;
mod writes;

pub use accesses::{AccessRejection, BodyOwnership, RejectedAccess, RejectionOrigin, rejected_accesses};
pub use callees::{
    CalledBody, ConstantCallee, DecodedBody, KnownCallees, SelectedResult, ViewedTypes, called_constants,
    condition_callees, declared_facts, evaluates_trusted, selection_facts, trusted_predicates, value_facts,
};
pub use cleanup::{CleanupReceiver, PathCleanup, ValueEnd, cleanup_order};
pub use completion::changed_inputs;
pub use dataflow::{
    BackwardAnalysis, BackwardResults, BodyLocation, ForwardAnalysis, ForwardResults, solve_backward, solve_forward,
};
pub use dense::{DenseIndex, DenseSet};
pub use diagnostic::{
    call_obligation, changed_input_diagnostic, missing_proof_diagnostics, unfollowed_requirement_diagnostics,
    unproven_postcondition_diagnostics, unproven_requirement_diagnostics, witness_transfer_diagnostics,
};
pub use elaboration::{CleanupTypes, MutualBorrow, UnfinishedEnd, cleanup_plan, mutually_borrowing_owners};
pub use element_diagnostic::element_obligation;
pub use emptied::{MovedTypes, UnrestoredMove, unrestored_moves};
pub use ended_diagnostic::ended_requirement_diagnostics;
pub use escapes::{
    BorrowExit, BorrowLimit, DefaultResult, EntryPaths, EscapingBorrow, default_result, escaping_borrows,
    escaping_borrows_on,
};
pub use facts::BodyFacts;
pub use filled_arrays::{SourceCount, SourceElements};
pub use initialization::{InitializationAnalysis, InitializationState, InitializationStatus};
pub use isolation_diagnostic::{unproven_isolation_diagnostics, unproven_isolation_promise_diagnostics};
pub use known::{
    CursorMeasures, CursorReturn, EndlessReturn, UnprovenIsolation, cleanups_promise, endless_return, named_facts,
    names_storage,
};
pub use last_copies::{CopyRules, last_copies};
pub use liveness::{LivenessAnalysis, LivenessState};
pub use loans::{
    BodyLoans, BorrowRules, ClosedStorage, DeclaredInputs, DeclaredIsolation, DefaultBorrow, ElementBound, EndChanges,
    InputBorrows, InputPart, InputPath, KeptParts, Loan, LoanAnalysis, LoanId, LoanOrigin, LoanState, Loans,
    OutsideResult, PlaceBehind, PlacedPart, PlacedPath, PlacedStatic, PlacedStep, PlacedStoredPart, SharedChanges,
    StaticPart, StoredBorrows, StoredPart, is_behind_reference,
};
pub use moves::{IncompleteEnd, incomplete_ends};
pub use needs::{
    calls_with_evident_requirements, calls_with_requirements, calls_with_trusted_guarantees, gets_trusted_evidence,
    transfers_values, uses_raw_memory,
};
pub use obligations::{BodyClauses, CompletionClauses, FinalizerPromise, Obligations, Postcondition};
pub use operator_diagnostic::operator_requirement;
pub use part_ends::{PartEnds, borrowed_ended_parts};
pub use paths::{MovePathId, MovePaths, PathReach, PathStep};
pub use promises::{
    Breach, BrokenPromise, CalledCode, EndingGuard, EndingPromise, EndingRule, ExecutionPromise, MissingElement,
    PromiseScan, PromisedEffect, PromisedEntries, ValueEnding, limits_writes,
};
pub use raw::{has_raw_accesses, raw_accesses};
pub use recursion::{
    CallSizes, CalledWith, InputChanges, InputSize, RecursiveCall, RemainingFunction, endless_call, input_sizes,
};
pub use suspension::{KeptValue, kept_values};
pub use terminal::{TerminalBreach, TerminalTypes, terminal_breaches};
pub use terms::{BodyTerms, BodyValueName, PredicateCondition, TermAnalysis, TermState};
pub use types::{BodyTypes, ContainedParts};
pub use unproven::{
    EndedRequirement, MissingProof, RequirementPoint, UnprovenClauses, UnprovenPostcondition, UnprovenRequirement,
    UnprovenValue,
};
pub use unread::{UnreadStore, unread_stores};
pub use value_diagnostic::{unproven_subject_diagnostics, unproven_value_diagnostics};
pub use values::{TypeRequirement, TypeRequirements, changed_types};
pub use writes::WriteSet;
