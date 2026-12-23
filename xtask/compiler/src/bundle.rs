use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use bray_target::{NativeTarget, TargetIdentity};

#[derive(Debug)]
pub(crate) struct NativeBuildOptions {
    output: PathBuf,
    target: Option<NativeTarget>,
}

impl NativeBuildOptions {
    pub(crate) fn output(&self) -> &Path {
        &self.output
    }

    pub(crate) const fn target(&self) -> Option<NativeTarget> {
        self.target
    }

    pub(crate) fn target_output(&self, target: NativeTarget) -> PathBuf {
        self.output.join(target.as_str())
    }
}

#[derive(Default)]
pub(crate) struct NativeBuildOptionsBuilder {
    output: Option<PathBuf>,
    target: Option<NativeTarget>,
}

impl NativeBuildOptionsBuilder {
    pub(crate) fn parse_option(
        &mut self,
        argument: &str,
        arguments: &mut impl Iterator<Item = String>,
    ) -> Result<bool, NativeBuildOptionsError> {
        match argument {
            "--output" if self.output.is_none() => {
                self.output = Some(PathBuf::from(required_value(arguments, "--output")?));

                Ok(true)
            }
            "--target" if self.target.is_none() => {
                let value = required_value(arguments, "--target")?;

                self.target = TargetIdentity::try_new(value.as_str())
                    .and_then(|identity| NativeTarget::for_identity(&identity))
                    .map(Some)
                    .ok_or(NativeBuildOptionsError::InvalidTarget(value))?;

                Ok(true)
            }
            "--output" | "--target" => Err(NativeBuildOptionsError::DuplicateOption(argument.to_owned())),
            _ => Ok(false),
        }
    }

    pub(crate) fn finish(self) -> Result<NativeBuildOptions, NativeBuildOptionsError> {
        let output = self.output.ok_or(NativeBuildOptionsError::MissingOutput)?;

        if output.as_os_str().is_empty() {
            return Err(NativeBuildOptionsError::EmptyOutput);
        }

        Ok(NativeBuildOptions { output, target: self.target })
    }
}

#[derive(Debug)]
pub(crate) enum NativeBuildOptionsError {
    MissingValue(&'static str),
    MissingOutput,
    EmptyOutput,
    InvalidTarget(String),
    DuplicateOption(String),
}

impl fmt::Display for NativeBuildOptionsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingValue(option) => write!(formatter, "missing value for {option}"),
            Self::MissingOutput => formatter.write_str("missing --output"),
            Self::EmptyOutput => formatter.write_str("--output cannot be empty"),
            Self::InvalidTarget(target) => write!(formatter, "unsupported native target: {target}"),
            Self::DuplicateOption(option) => write!(formatter, "duplicate option: {option}"),
        }
    }
}

pub(crate) struct DirectoryPublication {
    contents: PathBuf,
    destination: PathBuf,
    staging: tempfile::TempDir,
    work: PathBuf,
    previous: PathBuf,
    _lock: PublicationLock,
}

impl DirectoryPublication {
    pub(crate) fn recover(destination: &Path) -> Result<(), DirectoryPublicationError> {
        let previous = previous_directory(destination)?;

        if previous.exists() {
            let _lock = PublicationLock::acquire(destination)?;

            recover_previous(destination, &previous)?;
        }

        Ok(())
    }

    pub(crate) fn begin(destination: &Path, prefix: &str) -> Result<Self, DirectoryPublicationError> {
        let parent = destination.parent().unwrap_or_else(|| Path::new("."));

        fs::create_dir_all(parent).map_err(|error| DirectoryPublicationError::write(parent, error))?;

        let lock = PublicationLock::acquire(destination)?;
        let previous = previous_directory(destination)?;

        recover_previous(destination, &previous)?;

        let staging = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(parent)
            .map_err(DirectoryPublicationError::TemporaryDirectory)?;

        let contents = staging.path().join("contents");

        fs::create_dir(&contents).map_err(|error| DirectoryPublicationError::write(&contents, error))?;

        let work = staging.path().join("work");

        fs::create_dir(&work).map_err(|error| DirectoryPublicationError::write(&work, error))?;

        if previous.exists() {
            let obsolete = staging.path().join("abandoned-previous");

            rename_directory(&previous, &obsolete)
                .map_err(|error| DirectoryPublicationError::publish(&previous, &obsolete, error))?;
        }

        Ok(Self {
            contents,
            destination: destination.to_path_buf(),
            staging,
            work,
            previous,
            _lock: lock,
        })
    }

    pub(crate) fn contents(&self) -> &Path {
        &self.contents
    }

    pub(crate) fn work(&self) -> &Path {
        &self.work
    }

    pub(crate) fn publish(self) -> Result<PathBuf, DirectoryPublicationError> {
        let previous = &self.previous;
        let replaces_existing = self.destination.exists();

        if replaces_existing {
            rename_directory(&self.destination, previous)
                .map_err(|error| DirectoryPublicationError::publish(&self.destination, previous, error))?;
        }

        if let Err(error) = rename_directory(&self.contents, &self.destination) {
            let publication = DirectoryPublicationError::publish(&self.contents, &self.destination, error);

            if replaces_existing && let Err(error) = rename_directory(previous, &self.destination) {
                let rollback = DirectoryPublicationError::publish(previous, &self.destination, error);

                return Err(DirectoryPublicationError::Rollback {
                    publication: Box::new(publication),
                    rollback: Box::new(rollback),
                    preserved_previous: previous.to_path_buf(),
                });
            }

            return Err(publication);
        }

        if replaces_existing {
            let obsolete = self.staging.path().join("previous");

            rename_directory(previous, &obsolete)
                .map_err(|error| DirectoryPublicationError::publish(previous, &obsolete, error))?;
        }

        Ok(self.destination)
    }
}

fn previous_directory(destination: &Path) -> Result<PathBuf, DirectoryPublicationError> {
    let name = destination.file_name().ok_or_else(|| {
        DirectoryPublicationError::write(
            destination,
            std::io::Error::new(ErrorKind::InvalidInput, "destination has no file name"),
        )
    })?;

    let mut previous = OsString::from(".");

    previous.push(name);
    previous.push(".previous");

    Ok(destination.with_file_name(previous))
}

fn recover_previous(destination: &Path, previous: &Path) -> Result<(), DirectoryPublicationError> {
    if !destination.exists() && previous.exists() {
        rename_directory(previous, destination)
            .map_err(|error| DirectoryPublicationError::publish(previous, destination, error))?;
    }

    Ok(())
}

#[derive(Debug)]
pub(crate) enum DirectoryPublicationError {
    InProgress(PathBuf),
    TemporaryDirectory(std::io::Error),
    Rollback {
        publication: Box<Self>,
        rollback: Box<Self>,
        preserved_previous: PathBuf,
    },
    Io {
        action: &'static str,
        path: PathBuf,
        destination: Option<PathBuf>,
        source: std::io::Error,
    },
}

impl DirectoryPublicationError {
    fn write(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action: "write",
            path: path.to_path_buf(),
            destination: None,
            source,
        }
    }

    fn publish(path: &Path, destination: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action: "publish",
            path: path.to_path_buf(),
            destination: Some(destination.to_path_buf()),
            source,
        }
    }
}

impl fmt::Display for DirectoryPublicationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InProgress(path) => {
                write!(formatter, "directory publication is already in progress: {}", path.display())
            }
            Self::TemporaryDirectory(error) => {
                write!(formatter, "could not create staging directory: {error}")
            }
            Self::Rollback { publication, rollback, preserved_previous } => write!(
                formatter,
                "{publication}. Restoring the previous directory also failed: {rollback}. The previous directory is preserved under {}",
                preserved_previous.display()
            ),
            Self::Io { action, path, destination, source } => match destination {
                Some(destination) => {
                    write!(
                        formatter,
                        "failed to {action} {} to {}: {source}",
                        path.display(),
                        destination.display()
                    )
                }
                None => write!(formatter, "failed to {action} {}: {source}", path.display()),
            },
        }
    }
}

pub(crate) fn rename_directory(source: &Path, destination: &Path) -> std::io::Result<()> {
    bray_base::retry_permission_denied(|| fs::rename(source, destination))
}

struct PublicationLock {
    file: File,
}

impl PublicationLock {
    fn acquire(destination: &Path) -> Result<Self, DirectoryPublicationError> {
        let file_name = destination.file_name().ok_or_else(|| {
            DirectoryPublicationError::write(
                destination,
                std::io::Error::new(ErrorKind::InvalidInput, "destination has no file name"),
            )
        })?;

        let mut lock_name = OsString::from(file_name);

        lock_name.push(".lock");

        let path = destination.with_file_name(lock_name);

        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| DirectoryPublicationError::write(&path, error))?;

        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(TryLockError::WouldBlock) => Err(DirectoryPublicationError::InProgress(path)),
            Err(TryLockError::Error(error)) => Err(DirectoryPublicationError::write(&path, error)),
        }
    }
}

impl Drop for PublicationLock {
    /// Closing the file isn't enough: a process that is just starting can still share it and would keep the lock.
    fn drop(&mut self) {
        // The lock ends with the last copy of the file at the latest, so a failure only delays the next publication.
        let _ = self.file.unlock();
    }
}

fn required_value(
    arguments: &mut impl Iterator<Item = String>,
    option: &'static str,
) -> Result<String, NativeBuildOptionsError> {
    arguments.next().ok_or(NativeBuildOptionsError::MissingValue(option))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use bray_target::NativeTarget;

    use super::{DirectoryPublication, DirectoryPublicationError, NativeBuildOptionsBuilder, NativeBuildOptionsError};

    /// Selects the publication step that this test runs as a child of itself.
    const PUBLICATION_MODE: &str = "BRAY_PUBLICATION_TEST_MODE";

    #[test]
    fn process_restart_reuses_published_contents_after_interrupted_preparation() {
        if let Some(mode) = std::env::var_os(PUBLICATION_MODE) {
            publication_child(mode.to_str().expect("test mode"));

            return;
        }

        let directory = xtask::workspace::temporary_directory();
        let output = directory.path().join("bundle");

        // Captures the child's output, so its test result lines do not mix with this test's in the parent harness.
        let child = |mode: &str| {
            let child = std::process::Command::new(std::env::current_exe().expect("test executable"))
                .args([
                    "--exact",
                    "bundle::tests::process_restart_reuses_published_contents_after_interrupted_preparation",
                    "--nocapture",
                ])
                .env("BRAY_PUBLICATION_TEST_OUTPUT", &output)
                .env(PUBLICATION_MODE, mode)
                .output()
                .expect("publication subprocess");

            assert!(
                child.status.success(),
                "publication child {mode} failed\n{}\n{}",
                String::from_utf8_lossy(&child.stdout),
                String::from_utf8_lossy(&child.stderr)
            );
        };

        child("interrupt");
        assert!(!output.exists());
        child("publish");

        assert_eq!(std::fs::read(output.join("complete")).expect("published artifact"), b"complete");

        child("interrupt");

        assert_eq!(std::fs::read(output.join("complete")).expect("retained artifact"), b"complete");

        assert!(!output.join("partial").exists());
        child("publish");

        child("interrupt-replacement");
        assert!(!output.exists());
        child("recover");

        assert_eq!(
            std::fs::read(output.join("complete")).expect("recovered previous bundle"),
            b"complete"
        );

        child("interrupt-after-publication");
        child("recover");

        assert_eq!(
            std::fs::read(output.join("new")).expect("new published bundle retained"),
            b"new"
        );

        child("publish");
    }

    fn publication_child(mode: &str) {
        let output = PathBuf::from(std::env::var_os("BRAY_PUBLICATION_TEST_OUTPUT").expect("test output"));

        if mode == "recover" {
            DirectoryPublication::recover(&output).expect("recover publication");
            assert!(output.join("complete").is_file());

            return;
        }

        let publication = DirectoryPublication::begin(&output, "interrupted-publication-").expect("begin publication");

        if mode == "interrupt" {
            std::fs::write(publication.contents().join("partial"), b"partial").expect("partial artifact");

            // Exit without destructors, like an interrupted preparation process.
            std::process::exit(0);
        }

        if mode.starts_with("interrupt-") {
            std::fs::write(publication.contents().join("complete"), b"complete").expect("new complete artifact");

            std::fs::rename(&publication.destination, &publication.previous).expect("move previous bundle");

            if mode == "interrupt-after-publication" {
                std::fs::write(publication.contents().join("new"), b"new").expect("new marker");

                std::fs::rename(&publication.contents, &publication.destination).expect("publish replacement");
            }

            std::process::exit(0);
        }

        std::fs::write(publication.contents().join("complete"), b"complete").expect("complete artifact");

        publication.publish().expect("publish complete bundle");
    }

    #[test]
    fn native_build_options_require_an_output() {
        let result = NativeBuildOptionsBuilder::default().finish();

        assert!(matches!(result, Err(NativeBuildOptionsError::MissingOutput)));
    }

    #[test]
    fn native_build_options_accept_an_optional_target() {
        let mut options = NativeBuildOptionsBuilder::default();

        let mut arguments = [
            "output".to_owned(),
            "--target".to_owned(),
            "x86_64-pc-windows-msvc".to_owned(),
        ]
        .into_iter();

        let output = arguments.next().unwrap_or_else(|| panic!("output option value must exist"));

        assert!(
            options
                .parse_option("--output", &mut std::iter::once(output))
                .unwrap_or_else(|error| panic!("output option must parse: {error}"))
        );

        let target_option = arguments.next().unwrap_or_else(|| panic!("target option must exist"));

        assert!(
            options
                .parse_option(&target_option, &mut arguments)
                .unwrap_or_else(|error| panic!("target option must parse: {error}"))
        );

        let options = options
            .finish()
            .unwrap_or_else(|error| panic!("native build options must be complete: {error}"));

        assert_eq!(options.output(), PathBuf::from("output"));
        assert_eq!(options.target(), Some(NativeTarget::X86_64WindowsMsvc));

        assert_eq!(
            options.target_output(NativeTarget::X86_64WindowsMsvc),
            PathBuf::from("output").join("x86_64-pc-windows-msvc")
        );
    }

    #[test]
    fn directory_publication_recovers_preexisting_lock_file() {
        let directory = xtask::workspace::temporary_directory();

        let output = directory.path().join("bundle");
        let lock_path = directory.path().join("bundle.lock");

        fs::write(&lock_path, b"").unwrap_or_else(|error| panic!("stale lock file must be created: {error}"));

        let publication = DirectoryPublication::begin(&output, "bray-publication-test-")
            .unwrap_or_else(|error| panic!("publication must recover stale lock: {error}"));

        publication
            .publish()
            .unwrap_or_else(|error| panic!("publication must succeed: {error}"));

        assert!(lock_path.exists());
    }

    #[test]
    fn directory_publication_excludes_concurrent_publishers() {
        let directory = xtask::workspace::temporary_directory();

        let output = directory.path().join("bundle");
        let lock_path = directory.path().join("bundle.lock");

        let publication = DirectoryPublication::begin(&output, "bray-publication-test-")
            .unwrap_or_else(|error| panic!("first publication must begin: {error}"));

        assert!(matches!(
            DirectoryPublication::begin(&output, "bray-publication-test-"),
            Err(DirectoryPublicationError::InProgress(path)) if path == lock_path
        ));

        drop(publication);

        DirectoryPublication::begin(&output, "bray-publication-test-")
            .unwrap_or_else(|error| panic!("publication must resume after release: {error}"));
    }

    #[test]
    fn directory_publication_resumes_while_a_starting_process_holds_the_lock_file() {
        let directory = xtask::workspace::temporary_directory();

        let output = directory.path().join("bundle");

        let publication = DirectoryPublication::begin(&output, "bray-publication-test-")
            .unwrap_or_else(|error| panic!("first publication must begin: {error}"));

        // A process that starts on Unix shares the open files of its parent until it runs its own program.
        let _shared = publication
            ._lock
            .file
            .try_clone()
            .unwrap_or_else(|error| panic!("the lock file must be shared: {error}"));

        drop(publication);

        DirectoryPublication::begin(&output, "bray-publication-test-")
            .unwrap_or_else(|error| panic!("publication must resume after release: {error}"));
    }

    #[test]
    fn directory_publication_replaces_complete_existing_contents() {
        let directory = xtask::workspace::temporary_directory();

        let output = directory.path().join("bundle");

        fs::create_dir(&output).unwrap_or_else(|error| panic!("existing output must be created: {error}"));

        fs::write(output.join("previous"), b"previous")
            .unwrap_or_else(|error| panic!("existing artifact must be written: {error}"));

        let publication = DirectoryPublication::begin(&output, "bray-publication-test-")
            .unwrap_or_else(|error| panic!("publication must begin: {error}"));

        fs::write(publication.contents().join("current"), b"current")
            .unwrap_or_else(|error| panic!("staged artifact must be written: {error}"));

        publication
            .publish()
            .unwrap_or_else(|error| panic!("publication must replace existing output: {error}"));

        assert!(!output.join("previous").exists());

        assert_eq!(
            fs::read(output.join("current"))
                .unwrap_or_else(|error| panic!("published artifact must be readable: {error}")),
            b"current"
        );
    }
}
