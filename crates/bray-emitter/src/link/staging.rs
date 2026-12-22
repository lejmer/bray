use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bray_base::Cancellation;
use bray_linker::{LinkInputKind, LinkedArtifactKind, StagingPathKey};
use bray_native_artifact::{NativeContentDigest, NativeUnitKind};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};
use tempfile::{Builder, TempDir};

use crate::artifact::content::{open_content, validate_staged_content};
use crate::{
    ArtifactContribution, ArtifactId, ArtifactKind, ArtifactProducer, EmissionPlan, OutputSink, PlannedArtifact,
    PlannedArtifactDestination,
};

const LINK_TRANSACTION_PREFIX: &str = ".bray-link-transaction-";

/// Transactional emitter-owned storage for one native link operation.
pub struct LinkStaging {
    _transaction: TempDir,
    _operation: crate::ManagedOperation,
    inputs: Arc<[StagedArtifact]>,
    outputs: Arc<[LinkOutputStaging]>,
}

impl LinkStaging {
    pub(super) fn directory(&self) -> &Path {
        self._transaction.path()
    }

    /// Stages planned native inputs and reserves linked outputs without publishing either.
    pub fn prepare(
        plan: &EmissionPlan,
        contributions: impl IntoIterator<Item = ArtifactContribution>,
        cancellation: &dyn Cancellation,
    ) -> Result<Self, LinkStagingError> {
        if cancellation.is_cancelled() {
            return Err(LinkStagingError::Cancelled);
        }

        let operation = managed_operation(plan, cancellation)?;
        let contributions = contributions_by_id(contributions)?;

        let transaction_owner = plan.artifacts().first().ok_or(LinkStagingError::MissingArtifacts)?;

        let transaction = Builder::new()
            .prefix(LINK_TRANSACTION_PREFIX)
            .tempdir_in(operation.directory())
            .map_err(|error| LinkStagingError::Create {
                artifact: transaction_owner.id().clone(),
                kind: error.kind(),
            })?;

        let mut inputs = Vec::new();

        for planned in plan.staged_artifacts() {
            if cancellation.is_cancelled() {
                return Err(LinkStagingError::Cancelled);
            }

            let Some(contribution) = contributions.get(planned.id()) else {
                return Err(LinkStagingError::MissingContribution(planned.id().clone()));
            };

            validate_contribution(planned, contribution)?;

            let path = stage_input(contribution, transaction.path(), cancellation)?;

            // The typed staging record outlives this borrow from the immutable plan.
            let staged = StagedArtifact::try_new(planned.id().clone(), path.to_path_buf())
                .unwrap_or_else(|error| panic!("a staged input path lies inside the staging directory: {error:?}"));

            inputs.push(staged);
        }

        if let Some((artifact, _)) = contributions.into_iter().find(|(artifact, _)| {
            plan.artifact(artifact)
                .is_none_or(|planned| planned.destination() != &PlannedArtifactDestination::Stage)
        }) {
            return Err(LinkStagingError::UnexpectedContribution(artifact));
        }

        let mut outputs = Vec::new();

        for planned in plan
            .artifacts()
            .iter()
            .filter(|artifact| matches!(artifact.producer(), ArtifactProducer::Linker(_)))
        {
            if cancellation.is_cancelled() {
                return Err(LinkStagingError::Cancelled);
            }

            let path = reserve_output(planned, transaction.path(), cancellation)?;

            let kind = linked_kind(planned.id().kind())
                .ok_or_else(|| LinkStagingError::UnsupportedOutput(planned.id().clone()))?;

            let Some(path_key) = StagingPathKey::try_new(staging_key(planned.id())) else {
                return Err(LinkStagingError::InvalidStagingPath(planned.id().clone()));
            };

            // The typed output record outlives this borrow from the immutable plan.
            let output = LinkOutputStaging::try_new(planned.id().clone(), kind, path.to_path_buf(), path_key)
                .unwrap_or_else(|error| panic!("a reserved output path lies inside the staging directory: {error:?}"));

            outputs.push(output);
        }

        Ok(Self {
            _transaction: transaction,
            _operation: operation,
            inputs: inputs.into(),
            outputs: outputs.into(),
        })
    }

    /// Writes one authenticated package unit into this link transaction.
    pub fn stage_imported_native_unit(
        &self,
        ordinal: usize,
        kind: LinkInputKind,
        target: NativeTarget,
        bytes: &[u8],
        cancellation: &dyn Cancellation,
    ) -> Result<PathBuf, LinkStagingError> {
        let output_kind = match kind {
            LinkInputKind::RelocatableObject => TargetOutputKind::RelocatableObject,
            LinkInputKind::Bitcode => TargetOutputKind::BackendBitcode,
            LinkInputKind::Archive => TargetOutputKind::StaticLibrary,
            _ => panic!("imported package unit must be an object, bitcode, or archive"),
        };

        let name = TargetOutputName::for_native(target.object_format(), output_kind)
            .file_name(&format!("imported-{ordinal}"))
            .expect("generated imported unit name must be valid");

        self.write_native_input(&name, bytes, cancellation)
    }

    /// File stem of the archive that holds a product's packed runtime objects.
    pub const RUNTIME_OBJECT_ARCHIVE: &'static str = "runtime-objects";

    /// Packs object files into one archive in this link transaction, in the given order.
    ///
    /// Opening a file costs more than reading a small object, so a linker takes many objects faster from one archive.
    /// The archive has no symbol table, which a linker needs only to search for single members. Link it as a whole.
    pub fn stage_object_archive<'object>(
        &self,
        name: &str,
        target: NativeTarget,
        objects: impl IntoIterator<Item = (NativeContentDigest, &'object [u8])>,
        cancellation: &dyn Cancellation,
    ) -> Result<PathBuf, LinkStagingError> {
        let objects = objects
            .into_iter()
            .map(|(digest, bytes)| (NativeUnitKind::Object.file_name(digest, target), bytes))
            .collect::<Vec<_>>();

        let name = TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary)
            .file_name(name)
            .expect("generated object archive name must be valid");

        self.write_native_input(&name, &object_archive(&objects), cancellation)
    }

    fn write_native_input(
        &self,
        name: &str,
        contents: &[u8],
        cancellation: &dyn Cancellation,
    ) -> Result<PathBuf, LinkStagingError> {
        let path = self._transaction.path().join(name);

        let mut file = OpenOptions::new().write(true).create_new(true).open(&path).map_err(|error| {
            LinkStagingError::Storage(Box::new(crate::StorageError::io(&path, crate::StorageOperation::Create, error)))
        })?;

        for chunk in contents.chunks(64 * 1024) {
            if cancellation.is_cancelled() {
                return Err(LinkStagingError::Cancelled);
            }

            file.write_all(chunk).map_err(|error| {
                LinkStagingError::Storage(Box::new(crate::StorageError::io(
                    &path,
                    crate::StorageOperation::Write,
                    error,
                )))
            })?;
        }

        file.flush().map_err(|error| {
            LinkStagingError::Storage(Box::new(crate::StorageError::io(&path, crate::StorageOperation::Flush, error)))
        })?;

        Ok(path)
    }

    /// Returns completed staged inputs in deterministic plan order.
    pub fn inputs(&self) -> &[StagedArtifact] {
        &self.inputs
    }

    /// Returns reserved linked outputs in deterministic plan order.
    pub fn outputs(&self) -> &[LinkOutputStaging] {
        &self.outputs
    }
}

impl std::fmt::Debug for LinkStaging {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LinkStaging")
            .field("inputs", &self.inputs)
            .field("outputs", &self.outputs)
            .finish_non_exhaustive()
    }
}

/// Failure to prepare private native-link staging.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkStagingError {
    /// Managed staging ownership or cleanup failed with a specific path and cause.
    Storage(Box<crate::StorageError>),
    /// Cancellation was observed before staging completed.
    Cancelled,
    /// More than one contribution names the same planned artifact.
    DuplicateContribution(ArtifactId),
    /// A required staged artifact has no complete contribution.
    MissingContribution(ArtifactId),
    /// A contribution does not match its planned producer.
    InvalidContribution(ArtifactId),
    /// A contribution does not belong to a planned staged artifact.
    UnexpectedContribution(ArtifactId),
    /// The planned linker output has no native linked-artifact category.
    UnsupportedOutput(ArtifactId),
    /// A private staging path could not be represented by the typed link contract.
    InvalidStagingPath(ArtifactId),
    /// The emission plan contains no artifact that can own a private link transaction.
    MissingArtifacts,
    /// Private staging storage could not be created.
    Create {
        artifact: ArtifactId,
        kind: io::ErrorKind,
    },
    /// Immutable contribution content could not be read.
    Read {
        artifact: ArtifactId,
        kind: io::ErrorKind,
    },
    /// Private staging content could not be written.
    Write {
        artifact: ArtifactId,
        kind: io::ErrorKind,
    },
    /// Private staging content could not be flushed.
    Flush {
        artifact: ArtifactId,
        kind: io::ErrorKind,
    },
}

/// Encodes objects in the GNU archive format, which LLVM's linkers read for ELF and COFF.
fn object_archive(objects: &[(String, &[u8])]) -> Vec<u8> {
    fn member(archive: &mut Vec<u8>, name: &str, contents: &[u8]) {
        // Fixed times, owners and permissions keep the archive reproducible.
        let header = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 644, contents.len());

        assert_eq!(header.len(), 60, "archive member {name} must fit the fixed header fields");

        archive.extend_from_slice(header.as_bytes());
        archive.extend_from_slice(contents);

        // Members start at even offsets.
        if !contents.len().is_multiple_of(2) {
            archive.push(b'\n');
        }
    }

    let names = objects.iter().fold(String::new(), |names, (name, _)| names + name + "/\n");
    let mut archive = b"!<arch>\n".to_vec();
    let mut name_offset = 0;

    member(&mut archive, "//", names.as_bytes());

    for (name, contents) in objects {
        member(&mut archive, &format!("/{name_offset}"), contents);

        name_offset += name.len() + "/\n".len();
    }

    archive
}

fn contributions_by_id(
    contributions: impl IntoIterator<Item = ArtifactContribution>,
) -> Result<BTreeMap<ArtifactId, ArtifactContribution>, LinkStagingError> {
    let mut entries = BTreeMap::new();

    for contribution in contributions {
        // The map owns its Arc-backed identity independently of the contribution value.
        let id = contribution.id().clone();

        if entries.insert(id.clone(), contribution).is_some() {
            return Err(LinkStagingError::DuplicateContribution(id));
        }
    }

    Ok(entries)
}

fn validate_contribution(
    planned: &PlannedArtifact,
    contribution: &ArtifactContribution,
) -> Result<(), LinkStagingError> {
    if contribution.producer() != planned.producer() {
        return Err(LinkStagingError::InvalidContribution(planned.id().clone()));
    }

    Ok(())
}

fn stage_input(
    contribution: &ArtifactContribution,
    transaction: &Path,
    cancellation: &dyn Cancellation,
) -> Result<PathBuf, LinkStagingError> {
    if cancellation.is_cancelled() {
        return Err(LinkStagingError::Cancelled);
    }

    let artifact = contribution.id().clone();

    let path = transaction.join(transaction_input_name(&artifact));

    let mut staging = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| LinkStagingError::Create { artifact: artifact.clone(), kind: error.kind() })?;

    if cancellation.is_cancelled() {
        return Err(LinkStagingError::Cancelled);
    }

    let mut reader = open_content(contribution.content())
        .map_err(|kind| LinkStagingError::Read { artifact: artifact.clone(), kind })?;

    crate::artifact::content::copy_reader(&mut reader, &mut staging, cancellation).map_err(|error| {
        use crate::artifact::content::ContentCopyError;

        match error {
            ContentCopyError::Cancelled => LinkStagingError::Cancelled,
            ContentCopyError::Read(kind) => LinkStagingError::Read { artifact: artifact.clone(), kind },
            ContentCopyError::Write(kind) => LinkStagingError::Write { artifact: artifact.clone(), kind },
        }
    })?;

    if cancellation.is_cancelled() {
        return Err(LinkStagingError::Cancelled);
    }

    staging
        .flush()
        .map_err(|error| LinkStagingError::Flush { artifact, kind: error.kind() })?;

    validate_staged_content(&path, contribution.content().byte_len(), contribution.digest(), cancellation).map_err(
        |error| {
            let error = crate::StorageError::content(&path, error);

            if matches!(error.kind(), crate::StorageErrorKind::Cancelled) {
                LinkStagingError::Cancelled
            } else {
                LinkStagingError::Storage(Box::new(error))
            }
        },
    )?;

    Ok(path)
}

fn reserve_output(
    planned: &PlannedArtifact,
    transaction: &Path,
    cancellation: &dyn Cancellation,
) -> Result<PathBuf, LinkStagingError> {
    if cancellation.is_cancelled() {
        return Err(LinkStagingError::Cancelled);
    }

    let PlannedArtifactDestination::Publish(OutputSink::ManagedFilesystem { artifact, .. }) = planned.destination()
    else {
        panic!("planning publishes linked artifact {:?} to managed storage", planned.id());
    };

    let suffix = artifact
        .to_path_buf()
        .file_name()
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| LinkStagingError::InvalidStagingPath(planned.id().clone()))?;

    let directory = transaction.join(format!(
        "output-{}-{}",
        planned.id().kind().machine_key(),
        planned.id().ordinal(),
    ));

    std::fs::create_dir(&directory).map_err(|error| {
        LinkStagingError::Storage(Box::new(crate::StorageError::io(
            &directory,
            crate::StorageOperation::Create,
            error,
        )))
    })?;

    Ok(directory.join(suffix))
}

fn transaction_input_name(artifact: &ArtifactId) -> String {
    let mut name = format!("input-{}-{}", artifact.kind().machine_key(), artifact.ordinal());

    if artifact.kind() == ArtifactKind::BackendBitcode {
        name.push_str(".bc");
    }

    name
}

fn managed_operation(
    plan: &EmissionPlan,
    cancellation: &dyn Cancellation,
) -> Result<crate::ManagedOperation, LinkStagingError> {
    let root = plan
        .published_artifacts()
        .find_map(|artifact| match artifact.destination() {
            PlannedArtifactDestination::Publish(OutputSink::ManagedFilesystem { root, .. }) => Some(root),
            _ => None,
        })
        .expect("planning publishes linked artifacts to managed storage");

    crate::ManagedOperation::for_plan(root, plan, cancellation).map_err(|error| {
        if matches!(error.kind(), crate::StorageErrorKind::Cancelled) {
            LinkStagingError::Cancelled
        } else {
            LinkStagingError::Storage(Box::new(error))
        }
    })
}

const fn linked_kind(kind: ArtifactKind) -> Option<LinkedArtifactKind> {
    match kind {
        ArtifactKind::Executable => Some(LinkedArtifactKind::Executable),
        ArtifactKind::StaticLibrary => Some(LinkedArtifactKind::StaticLibrary),
        ArtifactKind::SharedLibrary => Some(LinkedArtifactKind::SharedLibrary),
        ArtifactKind::LinkedCompanion => Some(LinkedArtifactKind::DebugCompanion),
        ArtifactKind::Assembly
        | ArtifactKind::BackendIr
        | ArtifactKind::UnoptimizedBackendIr
        | ArtifactKind::BackendBitcode
        | ArtifactKind::RelocatableObject
        | ArtifactKind::ExecutableModule
        | ArtifactKind::DebugCompanion
        | ArtifactKind::PackageInterface
        | ArtifactKind::PackageNativeImplementation
        | ArtifactKind::PackageImplementation
        | ArtifactKind::DependencyMetadata
        | ArtifactKind::TestCatalog => None,
    }
}

fn staging_key(artifact: &ArtifactId) -> Arc<str> {
    format!(
        "{}:{}:{}:{}",
        artifact.product().package().as_str(),
        artifact.product().name(),
        artifact.kind().machine_key(),
        artifact.ordinal(),
    )
    .into()
}

/// Exact filesystem artifact retained for one native link operation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct StagedArtifact {
    pub(super) artifact: ArtifactId,
    pub(super) path: PathBuf,
}

impl StagedArtifact {
    /// Creates a completed staged artifact when its filesystem path is nonempty.
    pub fn try_new(artifact: ArtifactId, path: impl Into<PathBuf>) -> Result<Self, StagedArtifactBuildError> {
        let path = path.into();

        if path.as_os_str().is_empty() {
            return Err(StagedArtifactBuildError::EmptyPath);
        }

        Ok(Self { artifact, path })
    }

    /// Returns the artifact identity selected by the emission plan.
    pub const fn artifact(&self) -> &ArtifactId {
        &self.artifact
    }

    /// Returns the exact staged filesystem path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// A contract violation that prevents staged-artifact construction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StagedArtifactBuildError {
    /// The staged filesystem path is empty.
    EmptyPath,
}

/// Emitter-owned staging location for one planned linked output.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct LinkOutputStaging {
    pub(super) artifact: ArtifactId,
    pub(super) kind: LinkedArtifactKind,
    pub(super) path: PathBuf,
    pub(super) path_key: StagingPathKey,
}

impl LinkOutputStaging {
    /// Creates one linked-output staging location when its filesystem path is nonempty.
    pub fn try_new(
        artifact: ArtifactId,
        kind: LinkedArtifactKind,
        path: impl Into<PathBuf>,
        path_key: StagingPathKey,
    ) -> Result<Self, LinkOutputStagingBuildError> {
        let path = path.into();

        if path.as_os_str().is_empty() {
            return Err(LinkOutputStagingBuildError::EmptyPath);
        }

        Ok(Self { artifact, kind, path, path_key })
    }

    /// Returns the planned artifact that will receive the linked bytes.
    pub const fn artifact(&self) -> &ArtifactId {
        &self.artifact
    }

    /// Returns the native linked artifact category.
    pub const fn kind(&self) -> LinkedArtifactKind {
        self.kind
    }

    /// Returns the exact writable staging path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the normalized staging-path identity.
    pub const fn path_key(&self) -> &StagingPathKey {
        &self.path_key
    }
}

/// A contract violation that prevents linked-output staging construction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkOutputStagingBuildError {
    /// The linked-output staging path is empty.
    EmptyPath,
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use bray_codegen::{
        ArtifactContent, ArtifactDigest, ArtifactDigestAlgorithm, AssemblySyntaxKind, BackendSerializationOptions,
        DebugInformationMode, DebugInformationOutputMode, LinkableArtifactKind,
    };

    use super::{LinkStaging, linked_kind};
    use crate::test_support::{
        backend_capabilities, backend_identity, codegen_unit_key, executable_host_contract, product_identity,
        target_identity, target_output_description,
    };
    use crate::{
        ArtifactContribution, ArtifactKind, ArtifactRequirement, BackendEmissionPolicy, EmissionBackend,
        EmissionPlanner, EmissionRequest, ReplacementPolicy, RequestedArtifact, RequestedArtifactDestination,
    };

    #[test]
    fn linked_companions_use_debug_output_staging() {
        assert_eq!(
            linked_kind(ArtifactKind::LinkedCompanion),
            Some(bray_linker::LinkedArtifactKind::DebugCompanion)
        );
    }

    #[test]
    fn object_archives_keep_order_names_and_even_offsets() {
        let archive = super::object_archive(&[
            ("first-long-object-name.o".to_owned(), b"odd".as_slice()),
            ("second.o".to_owned(), b"even".as_slice()),
        ]);

        let expected = [
            "!<arch>\n",
            "//              0           0     0     644     36        `\n",
            "first-long-object-name.o/\nsecond.o/\n",
            "/0              0           0     0     644     3         `\n",
            "odd\n",
            "/26             0           0     0     644     4         `\n",
            "even",
        ]
        .concat();

        assert_eq!(String::from_utf8(archive).expect("the fixture archive is text"), expected);
    }

    #[test]
    fn link_staging_owns_validated_inputs_and_deterministic_output_keys() {
        let directory = bray_testing::temporary_directory();

        let plan = linked_plan(directory.path().to_owned());
        let contribution = staged_contribution(&plan, b"object bytes");

        let first = LinkStaging::prepare(&plan, [contribution.clone()], &never_cancelled)
            .unwrap_or_else(|error| panic!("first link staging must complete: {error:?}"));

        let input_path = first.inputs()[0].path().to_owned();

        let imported_path = first
            .stage_imported_native_unit(
                0,
                bray_linker::LinkInputKind::RelocatableObject,
                bray_target::NativeTarget::X86_64LinuxGnu,
                b"precompiled bytes",
                &never_cancelled,
            )
            .unwrap_or_else(|error| panic!("imported unit must stage: {error:?}"));

        assert_eq!(
            std::fs::read(&imported_path).unwrap_or_else(|error| panic!("imported unit must be readable: {error:?}")),
            b"precompiled bytes",
        );

        let archive_path = first
            .stage_imported_native_unit(
                1,
                bray_linker::LinkInputKind::Archive,
                bray_target::NativeTarget::X86_64WindowsMsvc,
                b"opaque archive bytes",
                &never_cancelled,
            )
            .unwrap_or_else(|error| panic!("opaque archive must stage: {error:?}"));

        assert_eq!(archive_path.extension().and_then(std::ffi::OsStr::to_str), Some("lib"));

        let output_path = first.outputs()[0].path().to_owned();
        let output_key = first.outputs()[0].path_key().clone();

        assert_eq!(
            std::fs::read(&input_path).unwrap_or_else(|error| panic!("staged input must be readable: {error:?}")),
            b"object bytes",
        );

        let output_directory = first.outputs()[0]
            .path()
            .parent()
            .unwrap_or_else(|| panic!("staged output must have a private directory"));

        let private_metadata = directory.path().join(".bray");

        assert!(output_directory.starts_with(private_metadata.join("operations")));
        assert_eq!(input_path.parent(), output_directory.parent());

        for output in first.outputs() {
            let planned = plan.artifact(output.artifact()).expect("fixture `artifact` call must succeed");

            let destination = match planned.destination() {
                crate::PlannedArtifactDestination::Publish(crate::OutputSink::Filesystem(path)) => path.clone(),
                crate::PlannedArtifactDestination::Publish(crate::OutputSink::ManagedFilesystem {
                    artifact, ..
                }) => artifact.to_path_buf(),
                _ => panic!("filesystem fixture has a published output name"),
            };

            assert_eq!(
                output.path().file_name(),
                destination.file_name(),
                "native embedded companion names must survive publication"
            );
        }

        let second = LinkStaging::prepare(&plan, [contribution], &never_cancelled)
            .unwrap_or_else(|error| panic!("second link staging must complete: {error:?}"));

        assert_eq!(first.inputs()[0].path().file_name(), second.inputs()[0].path().file_name());

        assert_eq!(first.outputs()[0].path().file_name(), second.outputs()[0].path().file_name());

        assert_ne!(first.outputs()[0].path(), second.outputs()[0].path());

        assert_eq!(first.outputs()[0].path_key(), second.outputs()[0].path_key());

        assert_eq!(first.outputs()[0].path_key(), &output_key);

        drop(first);

        assert!(!input_path.exists());
        assert!(!imported_path.exists());
        assert!(!output_path.exists());
        assert!(second.inputs()[0].path().exists());
        assert!(!second.outputs()[0].path().exists());

        assert!(second.outputs()[0].path().parent().is_some_and(std::path::Path::exists));
    }

    #[test]
    fn link_staging_marks_bitcode_for_compiler_driver_classification() {
        let directory = bray_testing::temporary_directory();

        let plan = linked_plan_with_linkable(directory.path().to_owned(), LinkableArtifactKind::BackendBitcode);

        let staging = LinkStaging::prepare(&plan, [staged_contribution(&plan, b"bitcode bytes")], &never_cancelled)
            .unwrap_or_else(|error| panic!("bitcode link staging must complete: {error:?}"));

        assert_eq!(staging.inputs()[0].path().extension(), Some(std::ffi::OsStr::new("bc")));
    }

    #[test]
    fn cancelled_link_staging_creates_no_transaction() {
        let directory = bray_testing::temporary_directory();

        let plan = linked_plan(directory.path().to_owned());
        let contribution = staged_contribution(&plan, b"object bytes");

        assert!(matches!(
            LinkStaging::prepare(&plan, [contribution], &always_cancelled),
            Err(super::LinkStagingError::Cancelled)
        ));
    }

    #[test]
    fn cancellation_after_staging_creation_discards_private_state() {
        let directory = bray_testing::temporary_directory();

        let plan = linked_plan(directory.path().to_owned());
        let contribution = staged_contribution(&plan, b"object bytes");
        let observed = Mutex::new(None);

        let cancellation = || {
            let mut directories = vec![directory.path().to_path_buf()];

            while let Some(parent) = directories.pop() {
                for entry in std::fs::read_dir(parent).expect("test staging root must be readable") {
                    let entry = entry.expect("test staging entry must be readable");

                    if !entry.file_type().expect("test staging entry must have a type").is_dir() {
                        continue;
                    }

                    if entry.file_name().to_string_lossy().starts_with(super::LINK_TRANSACTION_PREFIX) {
                        *observed.lock().expect("private link observation must be available") = Some(entry.path());

                        return true;
                    }

                    directories.push(entry.path());
                }
            }

            false
        };

        assert!(matches!(
            LinkStaging::prepare(&plan, [contribution], &cancellation),
            Err(super::LinkStagingError::Cancelled)
        ));

        let transaction = observed
            .into_inner()
            .expect("private link observation must be available")
            .expect("cancellation must occur after the link transaction is created");

        assert!(!transaction.exists());

        let selection = crate::StorageSelection {
            kind: Some(crate::StorageKind::Intermediates),
            ..crate::StorageSelection::default()
        };

        let rows =
            crate::inspect_storage(directory.path(), &selection, crate::StoragePolicy::default(), &never_cancelled)
                .expect("fixture storage must be inspectable");

        assert!(
            rows.iter()
                .all(|row| !row.active && row.category == crate::StorageCategory::Reclaimable)
        );

        crate::clean_storage(directory.path(), &selection, false, &never_cancelled)
            .expect("fixture storage cleanup must succeed");

        assert!(
            crate::inspect_storage(directory.path(), &selection, crate::StoragePolicy::default(), &never_cancelled)
                .expect("fixture storage must be inspectable")
                .is_empty()
        );
    }

    #[test]
    fn staged_content_preserves_the_exact_digest_failure() {
        let directory = bray_testing::temporary_directory();

        let plan = linked_plan(directory.path().to_owned());

        let planned = plan
            .staged_artifacts()
            .next()
            .unwrap_or_else(|| panic!("linked test plan must stage one input"));

        let content = ArtifactContent::try_memory(b"object bytes".as_slice())
            .unwrap_or_else(|error| panic!("test contribution must be valid: {error:?}"));

        let digest = ArtifactDigest::try_new(ArtifactDigestAlgorithm::Blake3, [0_u8; 32])
            .unwrap_or_else(|| panic!("test digest must be valid"));

        let contribution =
            ArtifactContribution::new(planned.id().clone(), planned.producer().clone(), content, Some(digest.clone()));

        let error = LinkStaging::prepare(&plan, [contribution], &never_cancelled)
            .expect_err("invalid staged contribution must fail storage validation");

        let super::LinkStagingError::Storage(error) = error else {
            panic!("invalid staged bytes must preserve a managed-storage failure");
        };

        assert!(matches!(
            error.kind(),
            crate::StorageErrorKind::ArtifactDigest { expected, .. } if expected == &digest
        ));
    }

    fn linked_plan(destination: std::path::PathBuf) -> crate::EmissionPlan {
        linked_plan_with_linkable(destination, LinkableArtifactKind::RelocatableObject)
    }

    fn linked_plan_with_linkable(
        destination: std::path::PathBuf,
        linkable: LinkableArtifactKind,
    ) -> crate::EmissionPlan {
        let backend = EmissionBackend::new(
            backend_identity(),
            backend_capabilities(),
            [codegen_unit_key(1)],
            BackendEmissionPolicy::new(
                DebugInformationMode::None,
                DebugInformationOutputMode::Omit,
                Some(linkable),
                BackendSerializationOptions::new(AssemblySyntaxKind::TargetDefault),
            ),
        );

        let request = EmissionRequest::try_new(
            product_identity(),
            crate::ProductKind::Executable,
            Some(executable_host_contract()),
            target_identity(),
            RequestedArtifactDestination::FilesystemDirectory(destination.into()),
            [RequestedArtifact::new(
                ArtifactKind::Executable,
                ArtifactRequirement::Required,
            )],
            ReplacementPolicy::RequireAbsent,
        )
        .unwrap_or_else(|error| panic!("test emission request must be valid: {error:?}"));

        EmissionPlanner::new(target_output_description(), Some(backend), None)
            .plan(request)
            .unwrap_or_else(|error| panic!("test emission plan must be valid: {error:?}"))
    }

    fn staged_contribution(plan: &crate::EmissionPlan, bytes: &[u8]) -> ArtifactContribution {
        let planned = plan
            .staged_artifacts()
            .next()
            .unwrap_or_else(|| panic!("linked test plan must stage one input"));

        let content = ArtifactContent::try_memory(bytes)
            .unwrap_or_else(|error| panic!("test contribution must be valid: {error:?}"));

        ArtifactContribution::new(planned.id().clone(), planned.producer().clone(), content, None)
    }

    fn never_cancelled() -> bool {
        false
    }

    fn always_cancelled() -> bool {
        true
    }
}
