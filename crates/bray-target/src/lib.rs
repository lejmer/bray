//! Stable target identities and machine-model contracts shared across compiler phases.

#![forbid(unsafe_code)]

mod control;
mod cpu;
mod identity;
mod layout;
mod machine;
mod native;
mod output;
mod profile;
mod properties;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use control::{InlineAssemblyOptions, InlineAssemblyUnknownOptions, TargetControlSupport};
pub use cpu::{BuildTarget, TargetCpu};
pub use identity::TargetIdentity;
pub use layout::{TargetLayoutContract, TargetValueLayout, allocation_count_limit};
pub use machine::{
    CodeModel, Endianness, LLVM_IMPORT_OPTION, LLVM_UNROLLING_OPTION, ObjectFormat, RelocationModel,
    TargetArchitecture, TargetMachineProperties, TargetMachinePropertiesError,
};
pub use native::NativeTarget;
pub use output::{
    DEBUG_BUNDLE_CONTENT, TargetOutputDescription, TargetOutputDescriptionBuildError, TargetOutputKind,
    TargetOutputName, TargetOutputNameBuildError,
};
pub use profile::{TargetProfile, TargetProfileBuildError};
pub use properties::{
    TargetAbiScalars, TargetAbiSupport, TargetAddressSpaces, TargetAlignmentLimits, TargetAtomicRepresentation,
    TargetAtomicRepresentationSupport, TargetAtomicSupport, TargetCDataModel, TargetCScalarKind,
    TargetForeignAbiContract, TargetNativeSymbolSupport, TargetOperationSupport, TargetPlatformIdentity,
    TargetProperties, TargetPropertyKind, TargetPropertyValue, TargetScalarKind, TargetScalarSupport,
};
