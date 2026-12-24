//! Target-independent protected-frame and execution-runtime services.

#![deny(unsafe_code)]

// rust-style: allow(separate-test-module, reason = "the file is test only support code that has its own tests, and it isn't a module of tests")
#[cfg(test)]
mod backing;
mod bootstrap;
mod cancellation;

// rust-style: allow(separate-test-module, reason = "the conformance suite runs the scheduler, lanes and tasks of the runtime through one shared contract")
#[cfg(test)]
mod conformance;
mod context;
mod event;
mod frame;

// rust-style: allow(separate-test-module, reason = "the file is test only support code that has its own tests, and it isn't a module of tests")
#[cfg(test)]
mod incident;
mod lane;
#[doc(hidden)]
pub mod native;
mod observation;
mod outcome;
mod outgoing;
mod product;
mod report_provider;
mod root;
mod scheduler;
mod task;
mod timeout;

#[cfg(test)]
mod test_support;

pub use cancellation::{CancellationContext, CancellationShield};
pub use context::{
    TaskExecutionContext, current_run_cancellation_observable, current_run_cancellation_requested,
    current_task_execution_context,
};
pub use frame::{
    ErasedProtectedFrame, ErasedSendableProtectedFrame, FrameContext, FrameExecutionState, FrameExit, FrameProgress,
    FrameSuspension, FrameSuspensionKind, ProtectedFrame, RuntimePanic, SendableProtectedFrame, erase_protected_frame,
    erase_sendable_protected_frame, resume_direct,
};
pub use lane::{ExecutionLane, ExecutionLaneSelectionError};
pub use observation::{
    CancellationObservation, ScheduledTaskSnapshot, ScheduledTaskState, SchedulerSnapshot, TaskSnapshot, TaskStartSite,
    TaskWakeCause,
};
pub use outcome::{RunOutcome, RunOutcomeKind};
#[cfg(test)]
pub(crate) use root::execute_synchronous_root;
pub use root::{RootCancellationHandle, RootCancellationSource};
pub use scheduler::{
    ReadyTask, Scheduler, SchedulerError, SchedulerLimits, TaskRegistration, TaskWakeHandle, TimerRegistration,
};
pub use task::{
    JoinWaitRegistration, JoinWake, TaskAdmission, TaskControlBlock, TaskFailureKind, TaskId, TaskObservationError,
    TaskResumeError, TaskResumeStatus, TaskStartError, TaskState,
};
pub use timeout::{RunTimeoutError, register_run_timeout};
