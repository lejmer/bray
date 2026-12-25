use crate::{
    NativeActivationExecution, NativeCleanupStorageShape, NativeFrameState, NativeInactiveFrame, NativeRunOutcome,
    NativeTaskHandle, NativeValueCleanupCallback,
};

/// Constructs one typed cleanup frame without executing its body. The caller
/// preadmits the concrete frame shape and retains the value and collection
/// until that frame retires. Construction returns its owned inactive token.
pub type NativeValueCleanupFactory = extern "C" fn(
    value: *mut u8,
    collection: &mut NativeRunOutcome,
    frame: &mut NativeInactiveFrame,
    outcome: &mut NativeRunOutcome,
);

/// Compiler-selected lifecycle operations for one concrete observation result.
/// The creating product retains these functions and backing descriptors until
/// the observation releases its provider reference.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeTaskObservationGlue {
    /// Creates the inactive computation that ends the result, including asynchronous finalization.
    pub resolve: Option<NativeValueCleanupFactory>,
    /// Broadcasts cancellation to the result's child runs.
    pub broadcast: Option<NativeValueCleanupCallback>,
    /// Ends the result for synchronous code, which waits for asynchronous finalization with its thread.
    pub end: Option<NativeValueCleanupCallback>,
    /// Concrete backing required by the resolution factory, or null if trivial.
    pub resolve_storage: *const NativeCleanupStorageShape,
    /// Checked requirements of synchronous result disposal.
    pub requirements: NativeFrameState,
    /// Final-consumer descriptor used to acquire the helper provider's root.
    pub provider: usize,
}

/// One resident Bray task-cell reference transported through the native bridge.
///
/// Only the Bray producer initializes this carrier after retaining its cell.
/// Moving it preserves that reference. Releasing it uses the Bray protocol.
/// It retains storage independently of the sole source resolution owner.
#[repr(C)]
#[derive(Debug)]
pub struct NativeTaskReference {
    address: usize,
    runtime: u64,
    handle: u64,
}

impl NativeTaskReference {
    /// Creates an empty destination for a Bray producer. It owns no cell.
    pub const fn empty() -> Self {
        Self { address: 0, runtime: 0, handle: 0 }
    }

    /// Returns the task identity without creating another resolution claim.
    pub fn task(&self) -> NativeTaskHandle {
        NativeTaskHandle::new(self.address as u64)
            .expect("a Bray-issued cell reference contains its stable task address")
    }
}

/// Read-only scheduling metadata copied from the Bray control record.
/// It grants no dispatch or terminal-result authority.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NativeTaskSnapshot {
    /// The retained activation root, or zero after retirement.
    pub root: usize,
    /// The current producer callback's frame address, or zero outside a callback.
    pub callback: usize,
    /// Admitted, active, executing, terminal, or resolved (zero through four).
    pub phase: u32,
    /// Whether the current callback may compose a child.
    pub resumable: u8,
    /// Whether frame retirement has been requested.
    pub retiring: u8,
    /// Whether all frame retirement callbacks have returned.
    pub retired: u8,
    /// Whether a dispatcher currently retains the run.
    pub dispatching: u8,
    /// The current checked continuation and lane requirements.
    pub execution: NativeActivationExecution,
}

/// Scoped native services borrowed by one Bray task dispatch.
/// Every callback and its selected context remain live until dispatch returns.
#[repr(C)]
#[derive(Debug)]
pub struct NativeTaskDispatchServices {
    /// Invokes the frame producer and contains native unwinding.
    pub invoke: for<'a> extern "C" fn(&mut crate::NativeActivationInvocation<'a>),
    /// Checks the active execution lane without changing the frame.
    pub ready: for<'a> extern "C" fn(&mut crate::NativeActivationInvocation<'a>),
    /// Delivers a registered task's wake notification.
    pub wake: extern "C" fn(&NativeTaskReference, u32) -> u32,
    /// Withdraws the suspended native wait when Source abandons ordinary work.
    pub cancel_wait: extern "C" fn(),
}

#[cfg(test)]
mod tests {
    use super::{NativeTaskDispatchServices, NativeTaskObservationGlue, NativeTaskReference, NativeTaskSnapshot};

    #[test]
    fn observation_glue_matches_bray_metadata() {
        assert_abi_layout!(NativeTaskObservationGlue, size: 48, align: 8, fields: {
            resolve: 0,
            broadcast: 8,
            end: 16,
            resolve_storage: 24,
            requirements: 32,
            provider: 40,
        });
    }

    #[test]
    fn task_reference_matches_bray_carrier() {
        assert_abi_layout!(NativeTaskReference, size: 24, align: 8, fields: {
            address: 0,
            runtime: 8,
            handle: 16,
        });
    }

    #[test]
    fn task_snapshot_matches_bray_metadata() {
        assert_abi_layout!(NativeTaskSnapshot, size: 88, align: 8, fields: {
            root: 0,
            callback: 8,
            phase: 16,
            resumable: 20,
            retiring: 21,
            retired: 22,
            dispatching: 23,
            execution: 24,
        });
    }

    #[test]
    fn task_dispatch_services_match_bray_callbacks() {
        assert_abi_layout!(NativeTaskDispatchServices, size: 32, align: 8, fields: {
            invoke: 0,
            ready: 8,
            wake: 16,
            cancel_wait: 24,
        });
    }
}
