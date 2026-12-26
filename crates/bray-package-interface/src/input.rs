use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// rust-style: allow(global-mutable-state, reason = "snapshots of the same path need different identities in one process")
static NEXT_FILE_SNAPSHOT: AtomicU64 = AtomicU64::new(1);

use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticIoErrorKind, DiagnosticKind, SeverityKind};

use crate::{
    InterfaceArtifactHash, InterfaceValidationError, InterfaceValidationLimits, PackageImplementationArtifact,
};

/// One immutable package artifact input, loaded only when its consumer demands it.
///
/// Two inputs for one path are equal when both name the same content through a digest or through their bytes.
#[derive(Clone, Debug)]
pub struct PackageArtifactInput {
    path: Arc<Path>,
    expected_digest: Option<[u8; 32]>,
    metadata_digest: Option<[u8; 32]>,
    file_snapshot: Option<u64>,
    supplied_bytes: Option<Arc<[u8]>>,
    initialization: Arc<Mutex<()>>,
    bytes: Arc<OnceLock<Result<Arc<[u8]>, PackageArtifactLoadError>>>,
    implementation: Arc<OnceLock<Result<PackageImplementationArtifact, PackageArtifactLoadError>>>,
}

impl PartialEq for PackageArtifactInput {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.expected_digest == other.expected_digest
            && self.metadata_digest == other.metadata_digest
            && self.file_snapshot == other.file_snapshot
            && self.supplied_bytes == other.supplied_bytes
    }
}

impl Eq for PackageArtifactInput {}

impl std::hash::Hash for PackageArtifactInput {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(
            &(
                &self.path,
                self.expected_digest,
                self.metadata_digest,
                self.file_snapshot,
                &self.supplied_bytes,
            ),
            state,
        );
    }
}

impl PackageArtifactInput {
    /// Selects a file with an optional BLAKE3 content digest without opening it.
    /// Clones retain the same lazy read snapshot.
    /// Without a content digest, a new handle establishes a new cache identity.
    pub fn file(path: impl Into<PathBuf>, expected_digest: Option<[u8; 32]>) -> Self {
        let mut input = Self::identified(path);

        input.expected_digest = expected_digest;

        if expected_digest.is_none() {
            input.file_snapshot = Some(
                NEXT_FILE_SNAPSHOT
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| current.checked_add(1))
                    .expect("package artifact snapshot identities exhausted"),
            );
        }

        input
    }

    /// Selects a path whose content the caller goes on to identify.
    fn identified(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Arc::from(path.into()),
            expected_digest: None,
            metadata_digest: None,
            supplied_bytes: None,
            file_snapshot: None,
            initialization: Arc::new(Mutex::new(())),
            bytes: Arc::new(OnceLock::new()),
            implementation: Arc::new(OnceLock::new()),
        }
    }

    /// Selects a packed artifact with an externally committed metadata identity.
    pub fn packed_file(path: impl Into<PathBuf>, metadata_digest: [u8; 32]) -> Self {
        let mut input = Self::identified(path);

        input.metadata_digest = Some(metadata_digest);

        input
    }

    /// Supplies immutable bytes directly, as used by in-process publication and tests.
    pub fn memory(path: impl Into<PathBuf>, bytes: impl Into<Arc<[u8]>>) -> Self {
        let mut input = Self::identified(path);

        input.supplied_bytes = Some(bytes.into());

        input
    }

    /// Supplies an implementation that has already passed container validation.
    pub fn implementation(path: impl Into<PathBuf>, artifact: PackageImplementationArtifact) -> Self {
        let mut input = Self::identified(path);

        input.metadata_digest = Some(*artifact.artifact_hash());

        input
            .implementation
            .set(Ok(artifact))
            .expect("new artifact input cache must be empty");

        input
    }

    /// Returns the selected path for provenance and diagnostics.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns bytes supplied by the request, without loading a file.
    pub fn supplied_bytes(&self) -> Option<&[u8]> {
        self.supplied_bytes.as_deref()
    }

    /// Returns the optional digest supplied by immutable package discovery.
    pub const fn expected_digest(&self) -> Option<[u8; 32]> {
        self.expected_digest
    }

    /// Reads and authenticates this input at most once within its immutable request.
    pub fn read(&self) -> Result<Arc<[u8]>, PackageArtifactLoadError> {
        if let Some(bytes) = self.bytes.get() {
            return bytes.clone();
        }

        let _initialization = self.initialization.lock().expect("artifact input initialization poisoned");

        self.read_bytes()
    }

    fn read_bytes(&self) -> Result<Arc<[u8]>, PackageArtifactLoadError> {
        self.bytes
            .get_or_init(|| {
                let bytes = match (&self.supplied_bytes, self.implementation.get()) {
                    (Some(bytes), _) => Arc::clone(bytes),
                    (None, Some(artifact)) => {
                        artifact.clone()?.shared_bytes().map_err(PackageArtifactLoadError::Validation)?
                    }
                    (None, _) => read_shared(&self.path).map_err(|error| PackageArtifactLoadError::Read {
                        path: self.path.to_path_buf(),
                        kind: error.kind(),
                    })?,
                };

                if let Some(expected) = self.expected_digest {
                    let actual = *blake3::hash(&bytes).as_bytes();

                    if expected != actual {
                        return Err(PackageArtifactLoadError::Validation(
                            InterfaceValidationError::ArtifactHashMismatch {
                                expected: InterfaceArtifactHash::from_bytes(expected),
                                actual: InterfaceArtifactHash::from_bytes(actual),
                            },
                        ));
                    }
                }

                if self.metadata_digest.is_some() {
                    let artifact = PackageImplementationArtifact::try_from_bytes(
                        Arc::clone(&bytes),
                        InterfaceValidationLimits::default(),
                    )
                    .map_err(PackageArtifactLoadError::Validation)?;

                    self.validate_metadata_digest(*artifact.artifact_hash())?;

                    // A complete read owns immutable bytes, so share its parsed metadata with later demands.
                    let _ = self.implementation.set(Ok(artifact));
                }

                Ok(bytes)
            })
            .clone()
    }

    /// Loads and validates an implementation container through the common package path.
    pub fn load_implementation(&self) -> Result<PackageImplementationArtifact, PackageArtifactLoadError> {
        if let Some(artifact) = self.implementation.get() {
            return artifact.clone();
        }

        let _initialization = self.initialization.lock().expect("artifact input initialization poisoned");

        self.implementation
            .get_or_init(|| {
                let limits = InterfaceValidationLimits::default();

                let has_bytes = self.supplied_bytes.is_some() || self.bytes.get().is_some();

                let artifact = if has_bytes {
                    PackageImplementationArtifact::try_from_bytes(self.read_bytes()?, limits)
                } else {
                    PackageImplementationArtifact::try_open(&self.path, limits)
                }
                .map_err(PackageArtifactLoadError::Validation)?;

                if !has_bytes && let Some(expected) = self.expected_digest {
                    artifact.verify_digest(expected).map_err(PackageArtifactLoadError::Validation)?;
                }

                self.validate_metadata_digest(*artifact.artifact_hash())?;

                Ok(artifact)
            })
            .clone()
    }
    fn validate_metadata_digest(&self, actual: [u8; 32]) -> Result<(), PackageArtifactLoadError> {
        if let Some(expected) = self.metadata_digest
            && expected != actual
        {
            return Err(PackageArtifactLoadError::Validation(
                InterfaceValidationError::ArtifactHashMismatch {
                    expected: InterfaceArtifactHash::from_bytes(expected),
                    actual: InterfaceArtifactHash::from_bytes(actual),
                },
            ));
        }

        Ok(())
    }
}

/// Reads a file directly into shared bytes. Reading it into a vector first would need every page twice.
fn read_shared(path: &Path) -> std::io::Result<Arc<[u8]>> {
    let mut file = std::fs::File::open(path)?;
    let length = usize::try_from(file.metadata()?.len()).map_err(|_| std::io::ErrorKind::FileTooLarge)?;
    let mut bytes = std::iter::repeat_n(0, length).collect::<Arc<[u8]>>();

    file.read_exact(Arc::get_mut(&mut bytes).expect("new bytes have one owner"))?;

    Ok(bytes)
}

/// An exact external failure while loading a selected package artifact.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackageArtifactLoadError {
    /// The selected artifact could not be read.
    Read {
        /// Path of the unreadable artifact.
        path: std::path::PathBuf,
        /// Host I/O failure category.
        kind: std::io::ErrorKind,
    },
    /// The artifact failed integrity or container validation.
    Validation(InterfaceValidationError),
}

impl PackageArtifactLoadError {
    /// Preserves the exact external cause as a structured compiler diagnostic.
    pub fn into_diagnostic(self) -> Diagnostic {
        match self {
            Self::Read { path, kind } => {
                Diagnostic::new(DiagnosticKind::PackageArtifactReadFailed, SeverityKind::Error)
                    .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind)))
                    .with_arg(DiagnosticArg::file_path(path))
            }
            Self::Validation(error) => error.into_diagnostic(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PackageArtifactInput, PackageArtifactLoadError};
    use crate::InterfaceValidationError;
    use std::hash::{Hash, Hasher};

    fn fingerprint(input: &PackageArtifactInput) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();

        input.hash(&mut hasher);

        hasher.finish()
    }

    #[test]
    fn file_handles_load_on_demand_and_isolate_replaced_files() {
        let directory = bray_testing::temporary_directory();
        let path = directory.path().join("library.brayimpl");
        let first = PackageArtifactInput::file(&path, None);
        let clone = first.clone();
        let identity = fingerprint(&first);

        std::fs::write(&path, b"first").expect("write first artifact");
        assert_eq!(first.read().expect("lazy read").as_ref(), b"first");
        std::fs::write(&path, b"second").expect("replace artifact");

        let second = PackageArtifactInput::file(&path, None);

        assert_eq!(clone.read().expect("same snapshot").as_ref(), b"first");
        assert_eq!(second.read().expect("new snapshot").as_ref(), b"second");
        assert_eq!(identity, fingerprint(&first));
        assert_eq!(first, clone);
        assert_ne!(first, second);
        assert_ne!(identity, fingerprint(&second));
    }

    #[test]
    fn known_content_identity_is_reusable_and_verified() {
        let directory = bray_testing::temporary_directory();
        let path = directory.path().join("library.brayimpl");
        let digest = *blake3::hash(b"expected").as_bytes();
        let first = PackageArtifactInput::file(&path, Some(digest));
        let second = PackageArtifactInput::file(&path, Some(digest));

        assert_eq!(first, second);
        std::fs::write(&path, b"wrong").expect("write mismatched artifact");

        assert!(matches!(
            first.read(),
            Err(PackageArtifactLoadError::Validation(
                InterfaceValidationError::ArtifactHashMismatch { .. }
            ))
        ));

        std::fs::write(&path, b"expected").expect("write expected artifact");

        assert_eq!(second.read().expect("authenticated read").as_ref(), b"expected");
    }

    #[test]
    fn a_metadata_digest_identifies_a_packed_file() {
        let first = PackageArtifactInput::packed_file("library.brayimpl", [1; 32]);

        assert_eq!(first, PackageArtifactInput::packed_file("library.brayimpl", [1; 32]));
        assert_ne!(first, PackageArtifactInput::packed_file("library.brayimpl", [2; 32]));
    }

    #[test]
    fn concurrent_acquisition_keeps_one_snapshot_through_path_replacement() {
        let bundle = crate::test_support::package_interface_export_bundle();

        let interface = crate::encode_package_interface(&bundle).expect("fixture package interface must encode");

        let artifact = crate::PackageImplementationArtifact::try_from_export_bundle(
            &interface,
            &bundle,
            crate::InterfaceValidationLimits::default(),
        )
        .expect("fixture from export bundle must succeed");

        let original = artifact.shared_bytes().expect("fixture `shared_bytes` call must succeed");

        let target = bray_target::NativeTarget::for_identity(artifact.identity().configuration().target())
            .expect("fixture `bray_target::NativeTarget::for_identity` call must succeed");

        let index = bray_native_artifact::NativeArtifactIndex::try_new(
            target,
            bray_native_artifact::NativeContentDigest::new([1; 32]),
            [],
            [],
        )
        .expect("fixture native artifact index must be valid")
        .encode()
        .expect("fixture artifact must encode");

        let replacement = artifact
            .try_native_only_artifact(&[(bray_native_artifact::NativeUnitKind::Object, &index)], &[])
            .expect("fixture native only artifact must succeed")
            .shared_bytes()
            .expect("fixture `shared_bytes` call must succeed");

        assert_ne!(original, replacement);

        for mode in 0..3 {
            let directory = bray_testing::temporary_directory();

            let path = directory.path().join("library.brayimpl");

            std::fs::write(&path, &original).expect("fixture contents must be written");

            let input = match mode {
                0 => PackageArtifactInput::file(&path, None),
                1 => PackageArtifactInput::packed_file(&path, *artifact.artifact_hash()),
                _ => PackageArtifactInput::file(&path, Some(*blake3::hash(&original).as_bytes())),
            };

            let (opened, ready) = std::sync::mpsc::channel();

            let (resume, released) = std::sync::mpsc::channel();

            let reader = input.clone();

            let reading = std::thread::spawn(move || {
                let _initialization = reader.initialization.lock().expect("fixture mutex must not be poisoned");

                // Pause the real bytes cell between acquisition and publication.
                reader
                    .bytes
                    .get_or_init(|| {
                        let bytes = std::fs::read(reader.path()).expect("fixture contents must be readable");

                        opened.send(()).expect("fixture channel must accept its message");

                        released.recv().expect("fixture channel must provide its message");

                        Ok(std::sync::Arc::from(bytes))
                    })
                    .clone()
                    .expect("fixture `clone` call must succeed")
            });

            ready.recv().expect("fixture channel must provide its message");

            std::fs::rename(&path, directory.path().join("original.brayimpl")).expect("fixture path must be renamed");

            std::fs::write(&path, &replacement).expect("fixture contents must be written");

            let loader = input.clone();

            let (completed, completion) = std::sync::mpsc::channel();

            let loading = std::thread::spawn(move || {
                completed
                    .send(loader.load_implementation())
                    .expect("fixture channel must accept its message");
            });

            assert!(matches!(
                completion.recv_timeout(std::time::Duration::from_millis(50)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));

            resume.send(()).expect("fixture channel must accept its message");

            let bytes = reading.join().expect("fixture worker must join successfully");

            let loaded = completion
                .recv()
                .expect("fixture channel must provide its message")
                .expect("successful fixture query must contain its expected result");

            loading.join().expect("fixture worker must join successfully");

            assert_eq!(bytes, original);
            assert_eq!(loaded.artifact_hash(), artifact.artifact_hash());

            assert_eq!(input.read().expect("fixture contents must be readable"), original);
        }
    }
}
