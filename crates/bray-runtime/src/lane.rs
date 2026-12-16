use bray_platform::RuntimeThreadId;
use bray_runtime_model::RuntimeCapability;

/// Exact runtime lane selected from checked state requirements.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ExecutionLane {
    /// Work may move between compatible runtime workers.
    Migratable,
    /// Movable work is conservatively pinned to one runtime worker.
    PinnedWorker(RuntimeThreadId),
    /// Work must remain on its originating runtime thread.
    OriginThread(RuntimeThreadId),
    /// Work must run on the distinguished process main thread.
    MainThread(RuntimeThreadId),
}

/// Failure to select a lane satisfying checked frame-state requirements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionLaneSelectionError {
    /// An origin-thread dependency conflicts with the main-thread requirement.
    ConflictingAffinity,
    /// The selected runtime lacks a required lane capability.
    MissingCapability(RuntimeCapability),
}
