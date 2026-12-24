use bray_bound_tree::BoundCallResult;
use bray_runtime_interface::ProtectedAsyncFrameId;
use bray_symbols::{CallableDefinitionId, TypeId};

use crate::{MirCall, MirFrameReference, MirFrameStateId, MirOperand, MirPlace, MirRuntimeReference, MirStorageId};

/// Terminal state published for one task run.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirTaskTerminalState {
    /// The task completed with a value.
    Completed(MirOperand),
    /// The task observed cancellation and owns its cancellation report.
    Cancelled(MirOperand),
    /// The task panicked with ownership of a panic report.
    Panicked(MirOperand),
}

/// Checked work captured by one newly constructed inactive future.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirFrameInitializer {
    /// Invoke an async callable when the frame is first driven.
    Callable(Box<MirCall>),
    /// Observe a task terminal result, optionally requesting cancellation first.
    TaskObservation {
        /// Owned task whose terminal result is observed.
        task: MirOperand,
        /// Checked lazy future produced by the task operation.
        result: bray_bound_tree::BoundFutureConstruction,
        /// Exact compiler-known variants used to form the observed result.
        variants: crate::MirRunResultVariants,
        /// Selected private observation-frame creation ABI role.
        runtime: MirRuntimeReference,
        /// Whether driving the frame first requests task cancellation.
        request_cancellation: bool,
    },
}

impl MirFrameInitializer {
    /// Returns the source-visible future type produced by this initializer.
    pub const fn future_type(&self) -> Option<TypeId> {
        match self {
            Self::Callable(call) => match call.result() {
                BoundCallResult::LazyFuture(result) => Some(result.future_type()),
                BoundCallResult::Immediate(_) => None,
            },
            Self::TaskObservation { result, .. } => Some(result.future_type()),
        }
    }
}

/// Explicit protected-frame and task operation selected by checked lowering.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirAsyncOperation {
    /// Create an inactive protected frame value.
    CreateFrame {
        /// Static or existential frame representation.
        frame: MirFrameReference,
        /// Deferred work captured by the frame.
        initializer: MirFrameInitializer,
    },
    /// Move an inactive frame before its first resume.
    MoveInactiveFrame {
        /// Static or existential frame representation.
        frame: MirFrameReference,
        /// Source frame storage.
        source: MirPlace,
        /// Destination frame storage.
        destination: MirPlace,
    },
    /// Enter or resume a protected frame state.
    ResumeFrame {
        /// Stable frame representation.
        frame: ProtectedAsyncFrameId,
        /// State being entered.
        state: MirFrameStateId,
        /// Stable frame storage.
        storage: MirStorageId,
        /// Selected private ABI role.
        runtime: MirRuntimeReference,
    },
    /// Compose a child frame directly into its active parent.
    ComposeAwaitedFrame {
        /// Parent protected frame.
        parent: ProtectedAsyncFrameId,
        /// Static or existential child frame representation.
        child: MirFrameReference,
        /// Parent continuation whose requirements remain live while the child executes.
        resume_state: MirFrameStateId,
        /// Inactive child frame value.
        frame: MirOperand,
        /// Whether completion, complete abandonment or retained quiescence owns the child.
        composition: crate::MirFrameComposition,
    },
    /// Consume the transferred child outcome and its typed result storage.
    CommitAwaitedCompletion {
        /// Static or existential child frame representation.
        child: MirFrameReference,
        /// The same destination supplied when composing this child.
        /// Absence consumes only the abandoned child's cleanup outcome.
        completion: Option<MirStorageId>,
    },
    /// Transfer an inactive frame into a newly started task.
    StartTask {
        /// Static or existential frame representation.
        frame: MirFrameReference,
        /// Inactive frame value.
        value: MirOperand,
        /// Selected private task-allocation ABI role.
        allocation: MirRuntimeReference,
        /// Selected private task-start ABI role.
        start: MirRuntimeReference,
    },
    /// Request cancellation without consuming the task or its result.
    RequestTaskCancellation {
        /// Task storage retained for resolution and terminal destruction.
        task: MirPlace,
        /// Selected private cancellation ABI role.
        runtime: MirRuntimeReference,
    },
    /// Read the cancellation delivery flag of this protected frame.
    ObserveFrameCancellation,
    /// Observe whether cancellation was requested for the current run.
    ObserveCurrentRunCancellation {
        /// Selected private cancellation-observation ABI role.
        runtime: MirRuntimeReference,
    },
    /// Resolve the task result while retaining its terminal control state.
    ResolveTask {
        /// Task storage retained until terminal destruction.
        task: MirPlace,
        /// Exact compiler-known variants used to form the terminal result.
        variants: crate::MirRunResultVariants,
        /// Selected private terminal-resolution ABI role.
        runtime: MirRuntimeReference,
    },
    /// Publish exactly one task terminal state.
    PublishTerminalState {
        /// Terminal state being published.
        state: MirTaskTerminalState,
        /// Selected private publication ABI role.
        runtime: MirRuntimeReference,
    },
    /// Broadcast cancellation through an inactive computation's captured owners.
    BroadcastInactiveFrame {
        /// Retained inactive owner whose captures receive cancellation.
        frame: MirOperand,
        /// Selected private broadcast ABI role.
        runtime: MirRuntimeReference,
    },
    /// Resolve an inactive future admitted at a synchronous ownership end.
    /// Its concrete captures must finish cleanup without suspension. The retained
    /// descriptor selects capture cleanup without entering the computation body.
    ResolveInactiveFrame {
        /// Inactive owner consumed exactly once with its backing and providers.
        frame: MirOperand,
        /// Selected synchronous lifecycle ABI role.
        runtime: MirRuntimeReference,
    },
    /// Quiesce an inactive future admitted at a synchronous cleanup boundary.
    /// Its concrete captures must finish quiescence without suspension. The frame
    /// stays owned and retained until its later destruction.
    QuiesceInactiveFrame {
        /// Retained inactive owner whose captures become quiescent.
        frame: MirOperand,
        /// Selected synchronous lifecycle ABI role.
        runtime: MirRuntimeReference,
    },
    /// Run an inactive computation to its end while the calling thread waits. Synchronous code uses it for an end that
    /// can wait, so the wait is no suspension point of the enclosing body.
    RunInactiveFrame {
        /// Inactive owner consumed exactly once with its backing and providers.
        frame: MirOperand,
        /// Selected execution ABI role.
        runtime: MirRuntimeReference,
    },
    /// Destroy quiescent captures and release their inactive computation's storage.
    DestroyInactiveFrame {
        /// Quiescent owner consumed exactly once.
        frame: MirOperand,
        /// Selected private lifecycle ABI role.
        runtime: MirRuntimeReference,
    },
    /// Report a cleanup failure that no code receives. The report borrows the failure, which the body still owns and
    /// ends afterwards.
    ReportCleanupIncident {
        /// Initialized failure that the report reads.
        incident: MirPlace,
        /// Finalizer or `exit` body that returned the failure.
        declaration: CallableDefinitionId,
        /// Selected private reporting ABI role.
        runtime: MirRuntimeReference,
    },
    /// Destroy terminal task control state exactly once.
    DestroyTerminalTask {
        /// Terminal task control state.
        task: MirOperand,
    },
}
