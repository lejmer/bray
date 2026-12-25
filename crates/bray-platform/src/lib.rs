//! Child processes of the compiler tools and the typed failures of their operations.

#![forbid(unsafe_code)]

mod error;
mod process;

pub use error::{PlatformError, PlatformErrorKind, PlatformOperation};
pub use process::{
    NativeChildProcess, NativeExitStatus, NativePipeReader, NativePipeWriter, NativeProcessCommand,
    NativeProcessOutput, NativeStdio,
};
