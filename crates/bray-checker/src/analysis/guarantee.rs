mod deferred;
mod diagnostic;
pub use diagnostic::portable_condition;
mod unwind;
pub use unwind::{UnwindCall, UnwindCandidate, check_unwind_candidate};
mod bounds;
mod check;
mod cleanup;
pub(crate) use cleanup::Plan as CleanupPlan;
mod completion;
mod current;
mod integer;
mod operation;
mod ownership;
mod postcondition;
mod predicate;
mod retirement;
mod state;
mod termination;
mod trusted;

pub use check::with_execution_candidate_checker;
pub(crate) use flow::{ExecutionFlowDomain, prepare_execution_flow};
pub(in crate::analysis) use flow::{ExecutionJoin, FormedReport, TaskSelection, join_shift, merge_execution};
pub(in crate::analysis) use state::ExecutionState;
pub(in crate::analysis) use trusted::{
    CallAdmissionChecks, ExitWrites, NormalReturn, OwnedReturnCondition, TrustedChecks,
};
pub(in crate::analysis) use trusted::{ReturnedCarrier, portable_carrier_path, portable_term};
mod flow;

pub(in crate::analysis) use cleanup::{
    CleanupMutation, CleanupObservation, CleanupSelection, CleanupTransition, Lifecycle, LifecycleInvocation, Observer,
};
