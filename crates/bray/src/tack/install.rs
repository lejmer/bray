use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bray_diagnostics::{
    DiagnosticBag, DiagnosticIoErrorKind, DiagnosticPathRequirement, DiagnosticProcessTermination,
    DiagnosticProjectCommandFailure, DiagnosticProjectOperation, DiagnosticProjectSelectionProblem,
};
use bray_platform::{NativeExitStatus, NativeProcessCommand};
use bray_project::ProjectPath;

use bray_tooling::CommandLineText;

use crate::tack::error::{operation_diagnostics, process_failure, selection_diagnostics};

pub(crate) fn install_git_repository(
    workspace_root: &Path,
    name: &CommandLineText,
    repository: &str,
) -> Result<(), DiagnosticBag> {
    let plan = GitInstallPlan::new(workspace_root, name, repository)?;

    prepare_install_destination(&plan)?;

    let status = native_process_status(
        OsStr::new("git"),
        &plan.arguments(),
        workspace_root,
        DiagnosticProjectOperation::GitClone,
    )?;

    if !status.success() {
        return Err(operation_diagnostics(DiagnosticProjectCommandFailure::ProcessExit {
            operation: DiagnosticProjectOperation::GitCloneStatus,
            program: PathBuf::from("git"),
            code: status.code(),
        }));
    }

    Ok(())
}

fn prepare_install_destination(plan: &GitInstallPlan) -> Result<(), DiagnosticBag> {
    require_owned_directory(plan.vendor_directory())?;

    require_missing_path(plan.destination())
}

fn require_owned_directory(path: &Path) -> Result<(), DiagnosticBag> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(operation_diagnostics(DiagnosticProjectCommandFailure::PathContract {
            operation: DiagnosticProjectOperation::VendorDirectory,
            path: path.to_owned(),
            requirement: DiagnosticPathRequirement::OwnedDirectory,
        })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            std::fs::create_dir(path).map_err(|error| {
                operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                    operation: DiagnosticProjectOperation::CreateVendorDirectory,
                    path: path.to_owned(),
                    error: DiagnosticIoErrorKind::from(error.kind()),
                })
            })?;

            let metadata = std::fs::symlink_metadata(path).map_err(|error| {
                operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                    operation: DiagnosticProjectOperation::VendorDirectory,
                    path: path.to_owned(),
                    error: DiagnosticIoErrorKind::from(error.kind()),
                })
            })?;

            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                Ok(())
            } else {
                Err(operation_diagnostics(DiagnosticProjectCommandFailure::PathContract {
                    operation: DiagnosticProjectOperation::VendorDirectory,
                    path: path.to_owned(),
                    requirement: DiagnosticPathRequirement::OwnedDirectory,
                }))
            }
        }
        Err(error) => Err(operation_diagnostics(DiagnosticProjectCommandFailure::Io {
            operation: DiagnosticProjectOperation::VendorDirectory,
            path: path.to_owned(),
            error: DiagnosticIoErrorKind::from(error.kind()),
        })),
    }
}

fn require_missing_path(path: &Path) -> Result<(), DiagnosticBag> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(operation_diagnostics(DiagnosticProjectCommandFailure::PathContract {
            operation: DiagnosticProjectOperation::VendorDirectory,
            path: path.to_owned(),
            requirement: DiagnosticPathRequirement::Missing,
        })),
        Err(error) => Err(operation_diagnostics(DiagnosticProjectCommandFailure::Io {
            operation: DiagnosticProjectOperation::VendorDirectory,
            path: path.to_owned(),
            error: DiagnosticIoErrorKind::from(error.kind()),
        })),
    }
}

pub(crate) fn run_project_process(
    program: &Path,
    arguments: &[OsString],
    workspace_root: &Path,
) -> Result<ExitCode, DiagnosticBag> {
    let arguments: Vec<_> = arguments.iter().map(OsString::as_os_str).collect();

    let status = native_process_status(
        program.as_os_str(),
        &arguments,
        workspace_root,
        DiagnosticProjectOperation::ProjectProcess,
    )?;

    if status.success() {
        return Ok(ExitCode::SUCCESS);
    }

    let termination = status
        .target_termination()
        .map(DiagnosticProcessTermination::Signal)
        .or_else(|| status.exception().map(DiagnosticProcessTermination::Exception));

    if let Some(termination) = termination {
        return Err(operation_diagnostics(DiagnosticProjectCommandFailure::ProgramEnded {
            program: program.to_owned(),
            termination,
        }));
    }

    let code = status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1);

    Ok(ExitCode::from(code))
}

fn native_process_status(
    program: &OsStr,
    arguments: &[&OsStr],
    working_directory: &Path,
    operation: DiagnosticProjectOperation,
) -> Result<NativeExitStatus, DiagnosticBag> {
    let mut command = NativeProcessCommand::new(program)
        .map_err(|error| operation_diagnostics(process_failure(operation, PathBuf::from(program), error)))?;

    for argument in arguments {
        command.arg(argument);
    }

    command.current_dir(working_directory);

    let mut child = command
        .spawn()
        .map_err(|error| operation_diagnostics(process_failure(operation, PathBuf::from(program), error)))?;

    child
        .wait()
        .map_err(|error| operation_diagnostics(process_failure(operation, PathBuf::from(program), error)))
}

#[derive(Debug, Eq, PartialEq)]
struct GitInstallPlan {
    name: String,
    repository: OsString,
    vendor_directory: PathBuf,
    destination: PathBuf,
}

impl GitInstallPlan {
    fn new(workspace_root: &Path, name: &CommandLineText, repository: &str) -> Result<Self, DiagnosticBag> {
        let invalid_name = || {
            selection_diagnostics(DiagnosticProjectSelectionProblem::InvalidInstallName(
                bray_diagnostics::DiagnosticSnippet::of(name),
            ))
        };

        if !workspace_root.is_absolute() || name.as_str().contains('/') || repository.is_empty() {
            return Err(invalid_name());
        }

        let portable = ProjectPath::try_relative(format!("vendor/{}", name.as_str())).ok_or_else(invalid_name)?;

        let name = name.as_str();

        let destination = portable.beneath(workspace_root);
        let vendor_directory = workspace_root.join("vendor");

        Ok(Self {
            name: name.to_owned(),
            repository: repository.into(),
            vendor_directory,
            destination,
        })
    }

    fn vendor_directory(&self) -> &Path {
        &self.vendor_directory
    }

    fn destination(&self) -> &Path {
        &self.destination
    }

    fn arguments(&self) -> [&OsStr; 5] {
        [
            OsStr::new("clone"),
            OsStr::new("--no-recurse-submodules"),
            OsStr::new("--"),
            &self.repository,
            self.destination.as_os_str(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use bray_diagnostics::{DiagnosticProcessTermination, DiagnosticProjectCommandFailure};

    use super::{GitInstallPlan, operation_diagnostics, prepare_install_destination};

    #[cfg(unix)]
    fn create_vendor_symlink(workspace: &Path, external: &Path) -> bool {
        std::os::unix::fs::symlink(external, workspace.join("vendor"))
            .unwrap_or_else(|error| panic!("test vendor symlink should be created: {error:?}"));

        true
    }

    #[cfg(windows)]
    fn create_vendor_symlink(workspace: &Path, external: &Path) -> bool {
        match std::os::windows::fs::symlink_dir(external, workspace.join("vendor")) {
            Ok(()) => true,
            Err(_) => false,
        }
    }

    #[test]
    fn a_crashed_program_is_reported_with_its_signal_or_exception() {
        let (program, arguments): (_, &[&str]) = if cfg!(windows) {
            ("cmd", &["/D", "/C", "exit -1073741819"])
        } else {
            ("sh", &["-c", "kill -SEGV $$"])
        };

        let diagnostics = super::run_project_process(
            Path::new(program),
            &arguments.iter().map(Into::into).collect::<Vec<_>>(),
            bray_testing::temporary_directory().path(),
        )
        .expect_err("a crash is a failure");

        let termination = if cfg!(windows) {
            DiagnosticProcessTermination::Exception(0xC000_0005)
        } else {
            DiagnosticProcessTermination::Signal(11)
        };

        assert_eq!(
            diagnostics,
            operation_diagnostics(DiagnosticProjectCommandFailure::ProgramEnded {
                program: program.into(),
                termination,
            })
        );
    }

    #[test]
    fn explicit_install_disables_recursive_repository_acquisition() {
        let directory = bray_testing::temporary_directory();
        let workspace = directory.path();

        let plan = GitInstallPlan::new(
            workspace,
            &crate::test_support::command_line_text("math"),
            "https://example.invalid/math.git",
        )
        .unwrap_or_else(|error| panic!("install plan should be valid: {error:?}"));

        assert_eq!(
            plan.arguments(),
            [
                OsStr::new("clone"),
                OsStr::new("--no-recurse-submodules"),
                OsStr::new("--"),
                OsStr::new("https://example.invalid/math.git"),
                workspace.join("vendor").join("math").as_os_str(),
            ]
        );
    }

    #[test]
    fn explicit_install_rejects_ambient_or_existing_destinations() {
        let directory = bray_testing::temporary_directory();
        let workspace = directory.path();

        assert!(
            GitInstallPlan::new(
                Path::new("project"),
                &crate::test_support::command_line_text("math"),
                "repository"
            )
            .is_err()
        );

        assert!(
            GitInstallPlan::new(workspace, &crate::test_support::command_line_text("../math"), "repository").is_err()
        );

        assert!(
            GitInstallPlan::new(workspace, &crate::test_support::command_line_text("math/tools"), "repository")
                .is_err()
        );

        assert!(GitInstallPlan::new(workspace, &crate::test_support::command_line_text("math"), "").is_err());

        std::fs::create_dir(workspace.join("vendor"))
            .unwrap_or_else(|error| panic!("test vendor directory should be created: {error:?}"));

        std::fs::create_dir(workspace.join("vendor").join("math"))
            .unwrap_or_else(|error| panic!("test destination should be created: {error:?}"));

        let plan = GitInstallPlan::new(workspace, &crate::test_support::command_line_text("math"), "repository")
            .unwrap_or_else(|error| panic!("install plan should be valid: {error:?}"));

        assert!(prepare_install_destination(&plan).is_err());
    }

    #[test]
    fn explicit_install_rejects_symlinked_vendor_ancestors() {
        let directory = bray_testing::temporary_directory();
        let workspace = directory.path().join("workspace");
        let external = directory.path().join("external");

        std::fs::create_dir(&workspace).unwrap_or_else(|error| panic!("test workspace should be created: {error:?}"));

        std::fs::create_dir(&external)
            .unwrap_or_else(|error| panic!("external directory should be created: {error:?}"));

        if !create_vendor_symlink(&workspace, &external) {
            return;
        }

        let plan = GitInstallPlan::new(&workspace, &crate::test_support::command_line_text("math"), "repository")
            .unwrap_or_else(|error| panic!("install plan should be valid: {error:?}"));

        assert!(prepare_install_destination(&plan).is_err());
        assert!(!external.join("math").exists());
    }
}
