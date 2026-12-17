mod candidate;
mod disposal;
mod inputs;
mod plan;
mod replay;
mod selection;
mod transition;

pub(in crate::analysis) use plan::Lifecycle;
pub(crate) use plan::Plan;
pub(in crate::analysis) use transition::{
    CleanupMutation, CleanupSelection, CleanupTransition, LifecycleInvocation, Observer,
};
