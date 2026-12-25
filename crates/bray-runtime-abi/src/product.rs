/// Version of native product-host records and execution callbacks.
pub const PRODUCT_HOST_ABI_VERSION: u32 = 1;

/// Stable identity of one loaded product instance.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeProductIdentity([u8; 32]);

impl NativeProductIdentity {
    /// Creates an identity from its exact compiler-generated digest.
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the exact identity digest.
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

/// Stable identity of one closed static instance.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeStaticIdentity([u8; 32]);

impl NativeStaticIdentity {
    /// Creates an identity from its exact compiler-generated digest.
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the exact identity digest.
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

/// Product-host lifecycle state.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeProductHostState(u32);

impl NativeProductHostState {
    /// The descriptor has not been formed by the runtime.
    pub const UNFORMED: Self = Self(0);
    /// New entries and provider roots may be acquired.
    pub const OPEN: Self = Self(1);
    /// New acquisitions are closed while existing obligations drain.
    pub const CLOSING: Self = Self(2);
    /// Cleanup finished and the product may be unloaded.
    pub const CLOSED: Self = Self(3);
    /// Descriptor validation or lifecycle execution failed.
    pub const FAILED: Self = Self(4);

    /// Returns the stable integer representation.
    pub const fn code(self) -> u32 {
        self.0
    }
}

/// Result category returned by one product-host control operation.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeProductHostStatus(u32);

impl NativeProductHostStatus {
    /// The requested operation completed.
    pub const SUCCESS: Self = Self(0);
    /// Existing obligations keep closure pending.
    pub const PENDING: Self = Self(1);
    /// The product is already closed to the requested acquisition.
    pub const CLOSED: Self = Self(2);
    /// The descriptor or requested transition is invalid.
    pub const INVALID_ARGUMENT: Self = Self(3);
    /// Cleanup completed with one or more contained incidents.
    pub const INCIDENTS: Self = Self(4);
    /// Runtime infrastructure could not preserve the host contract.
    pub const RUNTIME_FAILURE: Self = Self(5);
    /// Process-local identities for admitted asynchronous cleanup were exhausted.
    pub const IDENTITY_EXHAUSTED: Self = Self(6);
    /// Mandatory outgoing cleanup storage could not be admitted.
    pub const OUTGOING_STORAGE_UNAVAILABLE: Self = Self(7);

    /// Returns the stable integer representation.
    pub const fn code(self) -> u32 {
        self.0
    }
}

/// Operation accepted by the compiler-generated product-host control surface.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeProductHostOperation(u32);

impl NativeProductHostOperation {
    /// Form the descriptor and observe its initial open state.
    pub const FORM: Self = Self(0);
    /// Acquire one admitted product entry.
    pub const ACQUIRE_ENTRY: Self = Self(1);
    /// Release one admitted product entry.
    pub const RELEASE_ENTRY: Self = Self(2);
    /// Acquire one external provider-retention root.
    pub const ACQUIRE_EXTERNAL: Self = Self(3);
    /// Release one external provider-retention root.
    pub const RELEASE_EXTERNAL: Self = Self(4);
    /// Begin closure and finalize once every obligation is quiescent.
    pub const CLOSE: Self = Self(5);
    /// Observe current lifecycle and obligation state.
    pub const OBSERVE: Self = Self(6);
    /// Acquire one exact-thread attachment obligation.
    pub const ACQUIRE_ATTACHMENT: Self = Self(7);
    /// Release one exact-thread attachment obligation.
    pub const RELEASE_ATTACHMENT: Self = Self(8);
    /// Attach the current foreign thread to runtime execution.
    pub const ATTACH_CURRENT_THREAD: Self = Self(9);
    /// Detach the current foreign thread and resolve its exact-thread statics.
    pub const DETACH_CURRENT_THREAD: Self = Self(10);
    /// Close an executable root and resolve its implicit current-thread static obligations.
    /// Explicit foreign-thread attachments must be released by their original owner first.
    pub const FINISH_ROOT: Self = Self(11);

    /// Returns whether the value belongs to this ABI version.
    pub const fn is_known(self) -> bool {
        matches!(self.0, 0..=11)
    }

    /// Returns the stable integer representation.
    pub const fn code(self) -> u32 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::NativeProductHostOperation;

    #[test]
    fn operations_after_the_last_one_are_unknown() {
        assert!(!NativeProductHostOperation(12).is_known());
    }
}
