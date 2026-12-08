use std::fmt;
use std::path::{Path, PathBuf};

use super::invocation::USAGE;
use super::package::RuntimeArchiveKind;
use crate::bundle::{DirectoryPublicationError, NativeBuildOptionsError};

#[derive(Debug)]
pub(in crate::runtime_artifact) enum CommandError {
    Usage,
    UnexpectedArgument(String),
    UnknownInspection(String),
    MissingValue(&'static str),
    BuildOptions(NativeBuildOptionsError),
    Publication(DirectoryPublicationError),
    Workspace(String),
    InputIdentity(String),
    DependencyAudit(crate::dependency_audit::DependencyAuditError),
    NativeArchive(crate::native_archive::BuildError),
    Bootstrap(String),
    StandardLibraryBundle(String),
    Read {
        path: PathBuf,
        error: std::io::Error,
    },
    Write {
        path: PathBuf,
        error: std::io::Error,
    },
    MetadataContract,
    RoleContract(String),
    TemporaryDirectory(std::io::Error),
    NonUtf8Path,
    NonUtf8ArchiveListing(std::str::Utf8Error),
    Rustc(std::io::Error),
    NativeSymbolInspection(crate::native_symbols::InspectionError),
    NativeCompilerToolUnavailable(bray_tooling::LlvmToolPathError),
    NativeCompiler(std::io::Error),
    RuntimeRoleExports {
        kind: RuntimeArchiveKind,
        error: crate::native_symbols::ExportMismatch,
    },
    RuntimeComponentBoundary {
        kind: RuntimeArchiveKind,
        forbidden: Vec<String>,
    },
    RuntimePartitionTool(std::io::Error),
    RuntimePartitionToolUnavailable(bray_tooling::LlvmToolPathError),
    RuntimePartitionFailed,
    RuntimePartitionIndex(bray_native_artifact::NativeIndexError),
    RuntimePartitionResolution(bray_native_artifact::NativeResolutionError),
    RuntimePartitionMissingOwner(RuntimeArchiveKind),
    SynchronousLinkMapBoundary(String),
    BootstrapLinkMapBoundary(String),
    HostTarget,
    SmokeLinkFailed,
    SmokeExecution {
        name: &'static str,
        error: Box<xtask::validation_process::Failure>,
    },
    NativeSmokeLinkFailed(String),
    BootstrapSmokeOutput,
    ObservationSmoke(String),
    EntrySmoke(String),
    CleanupReportMissing,
}

impl CommandError {
    pub(in crate::runtime_artifact) fn read(path: &Path, error: std::io::Error) -> Self {
        Self::Read { path: path.to_path_buf(), error }
    }

    pub(in crate::runtime_artifact) fn write(path: &Path, error: std::io::Error) -> Self {
        Self::Write { path: path.to_path_buf(), error }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage => formatter.write_str(USAGE),
            Self::UnexpectedArgument(argument) => {
                write!(formatter, "unexpected runtime-artifact argument: {argument}")
            }
            Self::UnknownInspection(artifact) => write!(
                formatter,
                "unknown --inspect artifact {artifact}, expected assembly, backend-ir, \
                 unoptimized-backend-ir, backend-bitcode, or relocatable-object"
            ),
            Self::MissingValue(option) => {
                write!(formatter, "{option} requires a value")
            }
            Self::BuildOptions(error) => write!(formatter, "{error}"),
            Self::Publication(error) => write!(formatter, "{error}"),
            Self::Workspace(error) => formatter.write_str(error),
            Self::InputIdentity(error) => formatter.write_str(error),
            Self::DependencyAudit(error) => write!(formatter, "{error}"),
            Self::NativeArchive(error) => write!(formatter, "{error}"),
            Self::Bootstrap(error) | Self::StandardLibraryBundle(error) => formatter.write_str(error),
            Self::Read { path, error } => {
                write!(formatter, "could not read {}: {error}", path.display())
            }
            Self::Write { path, error } => {
                write!(formatter, "could not write {}: {error}", path.display())
            }
            Self::RoleContract(error) => formatter.write_str(error),
            Self::MetadataContract => formatter.write_str("runtime artifact metadata contract is invalid"),
            Self::TemporaryDirectory(error) => {
                write!(formatter, "could not create smoke-test directory: {error}")
            }
            Self::NonUtf8Path => formatter.write_str("runtime archive path is not valid UTF-8"),
            Self::NonUtf8ArchiveListing(error) => {
                write!(formatter, "runtime archive listing is not valid UTF-8: {error}")
            }
            Self::Rustc(error) => write!(formatter, "could not run rustc: {error}"),
            Self::NativeSymbolInspection(error) => {
                write!(formatter, "could not inspect runtime archive symbols: {error}")
            }
            Self::NativeCompilerToolUnavailable(error) => {
                write!(formatter, "clang is unavailable for runtime artifact inspection: {error}")
            }
            Self::NativeCompiler(error) => {
                write!(formatter, "could not run native compiler: {error}")
            }
            Self::RuntimeRoleExports { kind, error } => {
                write!(
                    formatter,
                    "runtime {kind:?} archive role exports do not match the catalog: {error}"
                )
            }
            Self::RuntimeComponentBoundary { kind, forbidden } => {
                write!(
                    formatter,
                    "runtime {kind:?} archive has forbidden exports [{}]",
                    forbidden.join(", ")
                )
            }
            Self::RuntimePartitionTool(error) => {
                write!(formatter, "could not run runtime archive partition tool: {error}")
            }
            Self::RuntimePartitionToolUnavailable(error) => {
                write!(formatter, "llvm-ar is unavailable for runtime archive partitioning: {error}")
            }
            Self::RuntimePartitionFailed => formatter.write_str("runtime archive partitioning failed"),
            Self::RuntimePartitionIndex(error) => {
                write!(formatter, "runtime member index is invalid: {error:?}")
            }
            Self::RuntimePartitionResolution(error) => {
                write!(formatter, "runtime member selection failed: {error:?}")
            }
            Self::RuntimePartitionMissingOwner(kind) => {
                write!(formatter, "runtime {kind:?} partition owns no archive members")
            }
            Self::SynchronousLinkMapBoundary(detail) => {
                write!(formatter, "synchronous runtime link map is invalid: {detail}")
            }
            Self::BootstrapLinkMapBoundary(detail) => {
                write!(formatter, "bootstrap runtime link map is invalid: {detail}")
            }
            Self::HostTarget => formatter.write_str("could not determine rustc host target"),
            Self::SmokeLinkFailed => formatter.write_str("runtime artifact smoke link failed"),
            Self::SmokeExecution { name, error } => {
                write!(formatter, "could not run {name} runtime smoke executable: {error}")
            }
            Self::NativeSmokeLinkFailed(name) => {
                write!(formatter, "{name} runtime smoke link failed")
            }
            Self::BootstrapSmokeOutput => formatter.write_str(
                "bootstrap report output did not preserve the complete streamed message and opaque entry failure",
            ),
            Self::ObservationSmoke(detail) => {
                write!(formatter, "observation runtime smoke failed: {detail}")
            }
            Self::EntrySmoke(detail) => {
                write!(formatter, "entry runtime smoke failed: {detail}")
            }
            Self::CleanupReportMissing => formatter.write_str("runtime smoke did not report its cleanup incident"),
        }
    }
}
