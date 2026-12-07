use bray_bound_tree::BoundUnitKey;
use bray_runtime_interface::{ExecutableHostEntryId, RootExecution};
use bray_symbols::TypeId;

use crate::{MirPlace, MirRuntimeReference};

/// Explicit compiler-generated product-host operation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirHostOperation {
    /// Initialize execution infrastructure for the entire product-host lifetime.
    InitializeRuntime {
        /// Selected private runtime-initialization ABI role.
        runtime: MirRuntimeReference,
    },
    /// Materialize one demanded static before product entry opens.
    MaterializeStatic {
        /// Exact static place whose initializer must complete.
        place: MirPlace,
    },
    /// Select one catalog entry admitted by the test runner.
    SelectTestEntry {
        /// Position of this source entry in the host contract.
        entry: ExecutableHostEntryId,
        /// Selected private test-entry-selection ABI role.
        runtime: MirRuntimeReference,
    },
    /// Establish and execute the selected source root.
    ExecuteRoot {
        /// Position of this source entry in the host contract.
        entry: ExecutableHostEntryId,
        /// Exact source unit selected as the product root.
        root: BoundUnitKey,
        /// Synchronous or protected-frame root execution.
        execution: RootExecution,
        /// Selected private root-execution ABI role.
        runtime: MirRuntimeReference,
    },
    /// Observe the root terminal record.
    ObserveRootTerminal {
        /// Position of this source entry in the host contract.
        entry: ExecutableHostEntryId,
        /// Selected private terminal-observation ABI role.
        runtime: MirRuntimeReference,
    },
    /// Map and release the observed terminal root payload.
    ResolveRootTerminal {
        /// Position of this source entry in the host contract.
        entry: ExecutableHostEntryId,
        /// Recoverable error type whose lifecycle the host resolves after reporting.
        error: Option<TypeId>,
        /// Selected private completion-release ABI role.
        completion: MirRuntimeReference,
        /// Selected private panic-reporting ABI role.
        panic: MirRuntimeReference,
        /// Selected private recoverable-entry-failure reporting ABI role.
        entry_failure: MirRuntimeReference,
    },
    /// Close root selection and begin product-static cleanup.
    BeginStaticCleanup,
    /// Retains product entry ownership until static cleanup begins.
    BeginProductEntry,
    /// Report and destroy cleanup incidents transferred to the host.
    ReportCleanupIncidents {
        /// Selected private cleanup-reporting ABI role.
        runtime: MirRuntimeReference,
    },
    /// Shut product execution infrastructure down in checked order.
    StructuredShutdown {
        /// Optional selected execution service retired before common host storage.
        execution: Option<MirRuntimeReference>,
        /// Selected private shutdown ABI role.
        runtime: MirRuntimeReference,
    },
}
