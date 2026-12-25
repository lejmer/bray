//! Stable native ABI primitives shared by generated code and linked runtime components.

#![forbid(unsafe_code)]

#[cfg(test)]
#[macro_use]
mod layout;
mod catalog;
mod numeric;
mod panic;
mod platform;
mod process;
mod product;
mod report_format;
mod runtime;
mod signature;
pub mod symbols;
mod temporal;
mod worker;

pub use numeric::{NativeComplexBits, NativeRealBits};
pub use panic::{NativePanicCause, NativeSourceAnchor};
pub use platform::{
    NativePlatformEnvironmentEntry, NativePlatformEnvironmentList, NativePlatformFileMetadata,
    NativePlatformFileOptions, NativePlatformPath, NativePlatformSpanList, NativePlatformStatus, NativePlatformText,
};
pub use process::{NativePlatformChildRequest, NativePlatformExitStatus};
pub use product::{
    NativeProductHostOperation, NativeProductHostState, NativeProductHostStatus, NativeProductIdentity,
    NativeStaticIdentity, PRODUCT_HOST_ABI_VERSION,
};
pub use report_format::NativeReportFormat;
pub use runtime::{
    MAX_PERFORMANCE_OBSERVATION_RECORDS, NativeEntryFailure, NativeFrameComposition, NativeFrameExit,
    NativeFrameProgressKind, NativeLaneRequirements, NativeRunState, NativeRuntimeStatus,
    PERFORMANCE_OBSERVATION_HEADER, PERFORMANCE_OBSERVATION_PATH_ENVIRONMENT,
};
pub use symbols::{
    MEMORY_ALLOCATION_OBSERVATION_SYMBOL, MEMORY_COPY_OBSERVATION_SYMBOL, MEMORY_OBSERVATION_BEGIN_SYMBOL,
    PERFORMANCE_INTERVAL_BEGIN_SYMBOL, PERFORMANCE_INTERVAL_END_SYMBOL,
};
pub use temporal::{
    NativePlatformDateTime, NativePlatformTemporalObservation, NativePlatformTemporalResolution,
    NativePlatformTemporalValue,
};

pub use signature::{PlatformAbiType, PlatformAbiValue, platform_signature_matches};
pub use worker::NativeWorkerFailure;
