//! The check of one MIR body against its declaration.
//!
//! Each body computes its shared facts once, and its flow-sensitive analyses run on one dataflow framework.

mod cleanup;
mod dataflow;
mod dense;
mod elaboration;
mod facts;
mod initialization;
mod liveness;
mod loans;
mod obligations;
mod operators;
mod parts;
mod paths;
mod raw;
mod terms;
#[cfg(test)]
mod test_support;
mod types;

pub use cleanup::{PathCleanup, ValueEnd, cleanup_order};
pub use dataflow::{
    BackwardAnalysis, BackwardResults, BodyLocation, ForwardAnalysis, ForwardResults, solve_backward, solve_forward,
};
pub use dense::{DenseIndex, DenseSet};
pub use elaboration::{CleanupTypes, cleanup_plan};
pub use facts::BodyFacts;
pub use initialization::{InitializationAnalysis, InitializationState, InitializationStatus};
pub use liveness::{LivenessAnalysis, LivenessState};
pub use loans::{Loan, LoanAnalysis, LoanConflict, LoanId, LoanState, Loans, loan_conflicts};
pub use obligations::{BodyClauses, FinalizerPromise, Obligations};
pub use paths::{MovePathId, MovePaths, PathReach, PathStep};
pub use raw::{has_raw_accesses, raw_accesses};
pub use terms::{BodyTerms, BodyValueName, PredicateCondition, TermAnalysis, TermState};
