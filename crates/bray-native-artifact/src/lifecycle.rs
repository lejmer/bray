use std::sync::Arc;

use bray_base::NonEmptySharedStr;
use bray_runtime_model::ExecutionLaneRequirement;
use bray_symbols::{CallableExecution, StaticStorageDuration};

/// A retained static's lifecycle contribution to the final linked image.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeStatic {
    symbol: NonEmptySharedStr,
    identity: [u8; 32],
    order_key: Arc<[u8]>,
    duration: StaticStorageDuration,
    dependencies: Arc<[[u8; 32]]>,
    cleanup_execution: Option<CallableExecution>,
    cleanup_lanes: &'static [ExecutionLaneRequirement],
}

impl NativeStatic {
    /// Creates a contribution naming an existing native static-host entry.
    pub fn new(
        symbol: NonEmptySharedStr,
        identity: [u8; 32],
        order_key: Arc<[u8]>,
        duration: StaticStorageDuration,
        dependencies: impl IntoIterator<Item = [u8; 32]>,
        cleanup_execution: Option<CallableExecution>,
        cleanup_lanes: impl IntoIterator<Item = ExecutionLaneRequirement>,
    ) -> Self {
        let mut dependencies = dependencies.into_iter().collect::<Vec<_>>();

        dependencies.sort_unstable();
        dependencies.dedup();

        Self {
            symbol,
            identity,
            order_key,
            duration,
            dependencies: dependencies.into(),
            cleanup_execution,
            cleanup_lanes: ExecutionLaneRequirement::set(cleanup_lanes),
        }
    }

    /// Returns the native static-host entry symbol.
    pub fn symbol(&self) -> &str {
        self.symbol.as_str()
    }

    /// Returns the portable static identity.
    pub const fn identity(&self) -> [u8; 32] {
        self.identity
    }

    /// Returns the portable structural cleanup ordering key.
    pub fn order_key(&self) -> &[u8] {
        &self.order_key
    }

    /// Returns the storage lifetime domain.
    pub const fn duration(&self) -> StaticStorageDuration {
        self.duration
    }

    /// Returns statics that must remain alive until this static is cleaned up.
    pub fn dependencies(&self) -> &[[u8; 32]] {
        &self.dependencies
    }

    /// Returns whether this static needs lifecycle hosting in an executable or test product.
    /// Exact-thread storage always needs the host's attachment identity, even without cleanup.
    pub fn requires_host(&self) -> bool {
        self.cleanup_execution.is_some() || self.duration == StaticStorageDuration::ExactThread
    }

    /// Returns the hosted cleanup execution required by this contribution.
    pub const fn cleanup_execution(&self) -> Option<CallableExecution> {
        self.cleanup_execution
    }

    /// Returns the execution lanes that this static's cleanup can require, in canonical order.
    pub const fn cleanup_lanes(&self) -> &'static [ExecutionLaneRequirement] {
        self.cleanup_lanes
    }
}
