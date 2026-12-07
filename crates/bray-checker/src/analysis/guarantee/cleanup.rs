mod candidate;
mod check;
mod disposal;
mod inputs;
mod plan;
mod replay;
mod selection;
mod transition;

pub(super) use candidate::ReachedCleanup;
pub(super) use check::{ReachedScopeCleanup, check_cleanup, check_scope_cleanup};
pub(in crate::analysis) use plan::Lifecycle;
pub(crate) use plan::Plan;
pub(in crate::analysis) use transition::{
    CleanupMutation, CleanupObservation, CleanupSelection, CleanupTransition, LifecycleInvocation, Observer,
};
