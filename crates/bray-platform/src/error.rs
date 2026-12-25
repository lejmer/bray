use std::fmt;
use std::io;

/// Native mechanism whose operation failed.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PlatformOperation {
    /// Create a child process.
    ProcessSpawn,
    /// Signal a child process.
    ProcessSignal,
    /// Observe or reap a child process.
    ProcessWait,
}

impl PlatformOperation {
    /// Returns the stable mechanism name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProcessSpawn => "process_spawn",
            Self::ProcessSignal => "process_signal",
            Self::ProcessWait => "process_wait",
        }
    }
}

/// Stable failure category independent of host error text.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PlatformErrorKind {
    /// The host operation returned an I/O error.
    Io(io::ErrorKind),
    /// Shared synchronization state was poisoned by a panic.
    SynchronizationPoisoned,
}

/// Typed native-mechanism failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PlatformError {
    operation: PlatformOperation,
    kind: PlatformErrorKind,
}

impl PlatformError {
    /// Creates a failure for one native operation.
    pub const fn new(operation: PlatformOperation, kind: PlatformErrorKind) -> Self {
        Self { operation, kind }
    }

    /// Converts a host I/O error without retaining host-authored text.
    pub fn from_io(operation: PlatformOperation, error: &io::Error) -> Self {
        Self::new(operation, PlatformErrorKind::Io(error.kind()))
    }

    /// Returns the failed native operation.
    pub const fn operation(self) -> PlatformOperation {
        self.operation
    }

    /// Returns the stable failure category.
    pub const fn kind(self) -> PlatformErrorKind {
        self.kind
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {:?}", self.operation.as_str(), self.kind)
    }
}

impl std::error::Error for PlatformError {}
