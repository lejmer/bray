/// Per-process file selected for opt-in performance observations.
pub const PERFORMANCE_OBSERVATION_PATH_ENVIRONMENT: &str = "BRAY_PERFORMANCE_OBSERVATION_PATH";

/// Versioned fixed-record performance observation stream header.
pub const PERFORMANCE_OBSERVATION_HEADER: [u8; 8] = *b"BRAYPO01";

/// Maximum number of performance events retained by one observed run.
pub const MAX_PERFORMANCE_OBSERVATION_RECORDS: u64 = 1_000_000;

/// Status returned by native runtime operations.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeRuntimeStatus(u32);

impl NativeRuntimeStatus {
    /// The operation completed successfully.
    pub const SUCCESS: Self = Self(0);
    /// Runtime infrastructure has not been initialized on this thread.
    pub const NOT_INITIALIZED: Self = Self(1);
    /// Runtime infrastructure is already initialized on this thread.
    pub const ALREADY_INITIALIZED: Self = Self(2);
    /// One ABI argument violates its declared contract.
    pub const INVALID_ARGUMENT: Self = Self(3);
    /// Runtime infrastructure could not preserve its execution contract.
    pub const RUNTIME_FAILURE: Self = Self(4);
    /// A runtime implementation panic was contained at the ABI boundary.
    pub const PANICKED: Self = Self(5);
    /// The requested task has not reached a terminal state.
    pub const PENDING: Self = Self(6);
    /// The supplied task handle does not identify owned runtime state.
    pub const UNKNOWN_TASK: Self = Self(7);
    /// Process-local identities or generations cannot advance safely.
    pub const IDENTITY_EXHAUSTED: Self = Self(8);
    /// Required outgoing cleanup storage could not be admitted.
    pub const OUTGOING_STORAGE_UNAVAILABLE: Self = Self(9);

    /// Preserves a status received from a native ABI result field.
    pub const fn from_code(code: u32) -> Self {
        Self(code)
    }

    /// Returns whether the operation completed successfully.
    pub const fn is_success(self) -> bool {
        self.0 == Self::SUCCESS.0
    }

    /// Returns the stable integer status code.
    pub const fn code(self) -> u32 {
        self.0
    }
}

/// Why an entry failed without a panic, as entry failure reporting receives it.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeEntryFailure(u32);

impl NativeEntryFailure {
    /// The entry returned an error.
    pub const ERROR: Self = Self(0);
    /// The entry was cancelled.
    pub const CANCELLED: Self = Self(1);
    /// The runtime could not run the entry.
    pub const NOT_RUN: Self = Self(2);

    /// Returns the stable integer reason code.
    pub const fn code(self) -> u32 {
        self.0
    }
}

/// Terminal state returned across the private native execution ABI.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeRunState(u32);

impl NativeRunState {
    /// The run completed normally.
    pub const COMPLETED: Self = Self(0);
    /// The run observed cooperative cancellation.
    pub const CANCELLED: Self = Self(1);
    /// The run terminated through panic propagation.
    pub const PANICKED: Self = Self(2);
    /// Runtime infrastructure could not execute the run.
    pub const RUNTIME_FAILURE: Self = Self(3);
    /// The observed run has not reached a terminal state.
    pub const PENDING: Self = Self(4);

    /// Returns the stable integer terminal-state code.
    pub const fn code(self) -> u32 {
        self.0
    }
}

/// Bitset of execution-lane requirements encoded by a generated frame state.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeLaneRequirements(u32);

impl NativeLaneRequirements {
    /// No additional lane requirement.
    pub const NONE: Self = Self(0);
    /// The distinguished main-thread lane is required.
    pub const MAIN_THREAD: Self = Self(1 << 0);

    /// Creates a requirement bitset from stable ABI bits.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Returns the stable requirement bits.
    pub const fn bits(self) -> u32 {
        self.0
    }
}

/// ABI-safe protected-frame progress category.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeFrameProgressKind(u32);

impl NativeFrameProgressKind {
    /// The frame suspended at the returned state.
    pub const SUSPENDED: Self = Self(0);
    /// The frame completed with the returned payload handle.
    pub const COMPLETED: Self = Self(1);
    /// The frame completed cancellation cleanup.
    pub const CANCELLED: Self = Self(2);
    /// The frame propagated the returned panic-report handle.
    pub const PANICKED: Self = Self(3);
    /// The generated frame violated its runtime contract.
    pub const RUNTIME_FAILURE: Self = Self(4);
    /// The frame yielded voluntarily at the returned state.
    pub const YIELDED: Self = Self(5);
    /// The frame awaits the task event identified by its payload.
    pub const TASK_EVENT: Self = Self(6);
    /// The frame waits for the end of the task identified by its payload.
    pub const TASK: Self = Self(7);

    /// Creates a progress category from its stable ABI code.
    pub const fn from_code(code: u32) -> Self {
        Self(code)
    }

    /// Returns the stable progress code.
    pub const fn code(self) -> u32 {
        self.0
    }
}

/// Ownership disposition selected before a child enters its enclosing run.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NativeFrameComposition {
    /// Transfer the produced result and retire the child.
    Completion = 0,
    /// Resolve captures and retire the child without entering its body.
    Abandon = 1,
}

impl NativeFrameComposition {
    /// Decodes the composition boundary's ownership disposition.
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Completion),
            1 => Some(Self::Abandon),
            _ => None,
        }
    }

    /// Returns the native boundary code.
    pub const fn code(self) -> u8 {
        self as u8
    }
}

/// ABI-safe protected-frame lifecycle exit category.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeFrameExit(u32);

impl NativeFrameExit {
    /// The frame completed normally.
    pub const COMPLETED: Self = Self(0);
    /// The frame completed cancellation cleanup.
    pub const CANCELLED: Self = Self(1);
    /// The frame propagated a panic report.
    pub const PANICKED: Self = Self(2);
    /// Runtime infrastructure could not continue execution.
    pub const RUNTIME_FAILURE: Self = Self(3);
    /// Resolve checked inactive captures synchronously without a task continuation.
    pub const SYNCHRONOUS_DISPOSAL: Self = Self(4);

    /// Returns the native boundary code.
    pub const fn code(self) -> u32 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NativeFrameExit, NativeFrameProgressKind, NativeLaneRequirements, NativeRunState, NativeRuntimeStatus,
    };

    #[test]
    fn scalar_runtime_values_have_the_native_abi_layout() {
        assert_abi_layout!(NativeRuntimeStatus, size: 4, align: 4, fields: {});
        assert_abi_layout!(NativeRunState, size: 4, align: 4, fields: {});
        assert_abi_layout!(NativeLaneRequirements, size: 4, align: 4, fields: {});
        assert_abi_layout!(NativeFrameProgressKind, size: 4, align: 4, fields: {});
        assert_abi_layout!(NativeFrameExit, size: 4, align: 4, fields: {});
    }
}
