use std::io::ErrorKind;
use std::path::PathBuf;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticDocumentParseKind, DiagnosticIoErrorKind, DiagnosticKind,
    DiagnosticProjectManifestField, SeverityKind,
};
use bray_symbols::{PackageIdentity, ProductIdentity};
use bray_target::{BuildTarget, TargetPropertyKind};

use super::diagnostic::invalid_manifest_diagnostic;
use crate::TargetPredicateValueKind;

/// Exact validation failure in a syntactically valid project manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectManifestProblem {
    violation: ProjectManifestViolation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ProjectManifestViolation {
    UnsupportedFormat {
        field: DiagnosticProjectManifestField,
        actual: u64,
        supported: u64,
    },
    InvalidPath {
        field: DiagnosticProjectManifestField,
        path: PathBuf,
    },
    InvalidName {
        field: DiagnosticProjectManifestField,
        value: bray_diagnostics::DiagnosticSnippet,
    },
    InvalidPackageVersion {
        field: DiagnosticProjectManifestField,
        value: bray_diagnostics::DiagnosticSnippet,
    },
    MissingWorkspacePackageVersion {
        field: DiagnosticProjectManifestField,
    },
    ReservedPackageIdentity {
        field: DiagnosticProjectManifestField,
        identity: bray_diagnostics::DiagnosticSnippet,
    },
    StandardLibraryPackageIdentityRequired {
        field: DiagnosticProjectManifestField,
        identity: bray_diagnostics::DiagnosticSnippet,
    },
    StandardLibraryRootPackageRequired {
        field: DiagnosticProjectManifestField,
        identity: bray_diagnostics::DiagnosticSnippet,
    },
    MissingSelection {
        field: DiagnosticProjectManifestField,
    },
    DuplicateSelection {
        field: DiagnosticProjectManifestField,
        value: bray_diagnostics::DiagnosticSnippet,
    },
    MissingRootPackage {
        field: DiagnosticProjectManifestField,
    },
    UndeclaredFeature {
        field: DiagnosticProjectManifestField,
        feature: bray_diagnostics::DiagnosticSnippet,
    },
    UnknownSourceRoot {
        field: DiagnosticProjectManifestField,
        root: bray_diagnostics::DiagnosticSnippet,
    },
    UnknownTarget {
        field: DiagnosticProjectManifestField,
        target: bray_diagnostics::DiagnosticSnippet,
    },
    UnknownCpu {
        cpu: bray_diagnostics::DiagnosticUnavailableCpu,
    },
    UnknownTargetPredicateProperty {
        field: DiagnosticProjectManifestField,
        property: bray_diagnostics::DiagnosticSnippet,
    },
    TargetPredicateValueKindMismatch {
        field: DiagnosticProjectManifestField,
        property: TargetPropertyKind,
        expected: TargetPredicateValueKind,
        actual: TargetPredicateValueKind,
    },
    UnknownDependencyPackage {
        field: DiagnosticProjectManifestField,
        package: PackageIdentity,
    },
    UnknownDependencyProduct {
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
    },
    DependencyProductNotLibrary {
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
    },
    DependencyTargetUnavailable {
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
        target: BuildTarget,
    },
    TestedLibraryOnNonTestProduct {
        field: DiagnosticProjectManifestField,
        product: bray_diagnostics::DiagnosticSnippet,
    },
    InvalidSourceRoot {
        field: DiagnosticProjectManifestField,
        path: PathBuf,
    },
    UnreadableSourceRoot {
        field: DiagnosticProjectManifestField,
        path: PathBuf,
        error: DiagnosticIoErrorKind,
    },
    UnreadablePackagePath {
        field: DiagnosticProjectManifestField,
        path: PathBuf,
        error: DiagnosticIoErrorKind,
    },
    SourceSymlink {
        field: DiagnosticProjectManifestField,
        path: PathBuf,
    },
    NonUtf8SourcePath {
        field: DiagnosticProjectManifestField,
        path: PathBuf,
    },
    DependencyCyclePackage {
        field: DiagnosticProjectManifestField,
        package: PackageIdentity,
    },
    DependencyCycleProduct {
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
    },
}

/// Stable category of an exact project-manifest validation failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectManifestProblemKind {
    /// The manifest revision is not supported.
    UnsupportedFormat,
    /// A manifest path violates the portable path contract.
    InvalidPath,
    /// A manifest name violates its field's grammar.
    InvalidName,
    /// A package version is not a valid semantic version.
    InvalidPackageVersion,
    /// A package inherits a version absent from its workspace.
    MissingWorkspacePackageVersion,
    /// An ordinary package claims the standard-library namespace.
    ReservedPackageIdentity,
    /// A standard-library package is outside its required namespace.
    StandardLibraryPackageIdentityRequired,
    /// A standard-library workspace selects the wrong root package.
    StandardLibraryRootPackageRequired,
    /// A required manifest selection is absent.
    MissingSelection,
    /// A canonical manifest selection occurs more than once.
    DuplicateSelection,
    /// A workspace root package is absent.
    MissingRootPackage,
    /// A product selects a feature its package does not declare.
    UndeclaredFeature,
    /// A product selects a source root its package does not declare.
    UnknownSourceRoot,
    /// A product selects a target its workspace does not declare.
    UnknownTarget,
    /// A target selects a CPU that it does not offer.
    UnknownCpu,
    /// A target predicate names a property outside the language-defined target profile.
    UnknownTargetPredicateProperty,
    /// A target predicate supplies a literal category its property does not accept.
    TargetPredicateValueKindMismatch,
    /// A dependency selects a package absent from the workspace inventory.
    UnknownDependencyPackage,
    /// A dependency selects a product absent from its package.
    UnknownDependencyProduct,
    /// A dependency selects a non-library product.
    DependencyProductNotLibrary,
    /// A dependency product does not support one selected target.
    DependencyTargetUnavailable,
    /// A non-test product selects a sibling library under test.
    TestedLibraryOnNonTestProduct,
    /// A declared source root cannot be read as a project source tree.
    InvalidSourceRoot,
    /// The host failed to read a declared source root.
    UnreadableSourceRoot,
    /// The host failed to read a workspace package path.
    UnreadablePackagePath,
    /// A project source tree contains a symbolic link.
    SourceSymlink,
    /// A project source tree contains a non-UTF-8 path.
    NonUtf8SourcePath,
    /// The project dependency graph contains a cycle.
    DependencyCycle,
}

impl ProjectManifestProblem {
    pub(super) fn into_violation(self) -> ProjectManifestViolation {
        self.violation
    }

    /// Returns the exact stable category of this validation failure.
    pub const fn kind(&self) -> ProjectManifestProblemKind {
        match self.violation {
            ProjectManifestViolation::UnsupportedFormat { .. } => ProjectManifestProblemKind::UnsupportedFormat,
            ProjectManifestViolation::InvalidPath { .. } => ProjectManifestProblemKind::InvalidPath,
            ProjectManifestViolation::InvalidName { .. } => ProjectManifestProblemKind::InvalidName,
            ProjectManifestViolation::InvalidPackageVersion { .. } => ProjectManifestProblemKind::InvalidPackageVersion,
            ProjectManifestViolation::MissingWorkspacePackageVersion { .. } => {
                ProjectManifestProblemKind::MissingWorkspacePackageVersion
            }
            ProjectManifestViolation::ReservedPackageIdentity { .. } => {
                ProjectManifestProblemKind::ReservedPackageIdentity
            }
            ProjectManifestViolation::StandardLibraryPackageIdentityRequired { .. } => {
                ProjectManifestProblemKind::StandardLibraryPackageIdentityRequired
            }
            ProjectManifestViolation::StandardLibraryRootPackageRequired { .. } => {
                ProjectManifestProblemKind::StandardLibraryRootPackageRequired
            }
            ProjectManifestViolation::MissingSelection { .. } => ProjectManifestProblemKind::MissingSelection,
            ProjectManifestViolation::DuplicateSelection { .. } => ProjectManifestProblemKind::DuplicateSelection,
            ProjectManifestViolation::MissingRootPackage { .. } => ProjectManifestProblemKind::MissingRootPackage,
            ProjectManifestViolation::UndeclaredFeature { .. } => ProjectManifestProblemKind::UndeclaredFeature,
            ProjectManifestViolation::UnknownSourceRoot { .. } => ProjectManifestProblemKind::UnknownSourceRoot,
            ProjectManifestViolation::UnknownTarget { .. } => ProjectManifestProblemKind::UnknownTarget,
            ProjectManifestViolation::UnknownCpu { .. } => ProjectManifestProblemKind::UnknownCpu,
            ProjectManifestViolation::UnknownTargetPredicateProperty { .. } => {
                ProjectManifestProblemKind::UnknownTargetPredicateProperty
            }
            ProjectManifestViolation::TargetPredicateValueKindMismatch { .. } => {
                ProjectManifestProblemKind::TargetPredicateValueKindMismatch
            }
            ProjectManifestViolation::UnknownDependencyPackage { .. } => {
                ProjectManifestProblemKind::UnknownDependencyPackage
            }
            ProjectManifestViolation::UnknownDependencyProduct { .. } => {
                ProjectManifestProblemKind::UnknownDependencyProduct
            }
            ProjectManifestViolation::DependencyProductNotLibrary { .. } => {
                ProjectManifestProblemKind::DependencyProductNotLibrary
            }
            ProjectManifestViolation::DependencyTargetUnavailable { .. } => {
                ProjectManifestProblemKind::DependencyTargetUnavailable
            }
            ProjectManifestViolation::TestedLibraryOnNonTestProduct { .. } => {
                ProjectManifestProblemKind::TestedLibraryOnNonTestProduct
            }
            ProjectManifestViolation::InvalidSourceRoot { .. } => ProjectManifestProblemKind::InvalidSourceRoot,
            ProjectManifestViolation::UnreadableSourceRoot { .. } => ProjectManifestProblemKind::UnreadableSourceRoot,
            ProjectManifestViolation::UnreadablePackagePath { .. } => ProjectManifestProblemKind::UnreadablePackagePath,
            ProjectManifestViolation::SourceSymlink { .. } => ProjectManifestProblemKind::SourceSymlink,
            ProjectManifestViolation::NonUtf8SourcePath { .. } => ProjectManifestProblemKind::NonUtf8SourcePath,
            ProjectManifestViolation::DependencyCyclePackage { .. }
            | ProjectManifestViolation::DependencyCycleProduct { .. } => ProjectManifestProblemKind::DependencyCycle,
        }
    }
}

/// A structured project graph loading failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectLoadError {
    /// A generator declaration, input, execution, or output violates its closed contract.
    Generator {
        /// Owning package manifest.
        path: PathBuf,
        /// Package-qualified generator.
        generator: crate::GeneratorIdentity,
        /// Specific locale-neutral failure with its known context.
        failure: bray_diagnostics::DiagnosticProjectGeneratorFailure,
    },
    /// A required workspace or package manifest could not be read.
    ReadManifest {
        /// Manifest path.
        path: PathBuf,
        /// Structured host I/O category.
        kind: ErrorKind,
    },
    /// A required manifest is not valid UTF-8 JSON matching the Bray schema.
    ParseManifest {
        /// Manifest path.
        path: PathBuf,
        /// Stable parser failure category.
        kind: DiagnosticDocumentParseKind,
        /// One-based line reported by the parser.
        line: u64,
        /// One-based column reported by the parser.
        column: u64,
    },
    /// A manifest value violates a Bray project invariant.
    InvalidManifest {
        /// Manifest path.
        path: PathBuf,
        /// Exact locale-neutral validation category and payload.
        problem: ProjectManifestProblem,
    },
}

impl ProjectLoadError {
    fn manifest_problem(path: PathBuf, violation: ProjectManifestViolation) -> Self {
        Self::InvalidManifest {
            path,
            problem: ProjectManifestProblem { violation },
        }
    }

    pub(crate) fn unsupported_format(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        actual: u64,
        supported: u64,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::UnsupportedFormat { field, actual, supported })
    }

    pub(crate) fn invalid_path(manifest: PathBuf, field: DiagnosticProjectManifestField, path: PathBuf) -> Self {
        Self::manifest_problem(manifest, ProjectManifestViolation::InvalidPath { field, path })
    }

    pub(crate) fn invalid_name(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        value: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::InvalidName { field, value })
    }

    pub(crate) fn invalid_package_version(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        value: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::InvalidPackageVersion { field, value })
    }

    pub(crate) fn missing_workspace_package_version(path: PathBuf, field: DiagnosticProjectManifestField) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::MissingWorkspacePackageVersion { field })
    }

    pub(crate) fn reserved_package_identity(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        identity: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::ReservedPackageIdentity { field, identity })
    }

    pub(crate) fn standard_library_package_identity_required(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        identity: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(
            path,
            ProjectManifestViolation::StandardLibraryPackageIdentityRequired { field, identity },
        )
    }

    pub(crate) fn standard_library_root_package_required(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        identity: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(
            path,
            ProjectManifestViolation::StandardLibraryRootPackageRequired { field, identity },
        )
    }

    pub(crate) fn missing_selection(path: PathBuf, field: DiagnosticProjectManifestField) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::MissingSelection { field })
    }

    pub(crate) fn duplicate_selection(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        value: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::DuplicateSelection { field, value })
    }

    pub(crate) fn missing_root_package(path: PathBuf, field: DiagnosticProjectManifestField) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::MissingRootPackage { field })
    }

    pub(crate) fn undeclared_feature(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        feature: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::UndeclaredFeature { field, feature })
    }

    pub(crate) fn unknown_source_root(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        root: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::UnknownSourceRoot { field, root })
    }

    pub(crate) fn unknown_target(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        target: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::UnknownTarget { field, target })
    }

    pub(crate) fn unknown_cpu(path: PathBuf, cpu: bray_diagnostics::DiagnosticUnavailableCpu) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::UnknownCpu { cpu })
    }

    pub(crate) fn unknown_target_predicate_property(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        property: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(
            path,
            ProjectManifestViolation::UnknownTargetPredicateProperty { field, property },
        )
    }

    pub(crate) fn target_predicate_value_kind_mismatch(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        property: TargetPropertyKind,
        expected: TargetPredicateValueKind,
        actual: TargetPredicateValueKind,
    ) -> Self {
        Self::manifest_problem(
            path,
            ProjectManifestViolation::TargetPredicateValueKindMismatch { field, property, expected, actual },
        )
    }

    pub(crate) fn unknown_dependency_package(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        package: PackageIdentity,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::UnknownDependencyPackage { field, package })
    }

    pub(crate) fn unknown_dependency_product(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::UnknownDependencyProduct { field, product })
    }

    pub(crate) fn dependency_product_not_library(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::DependencyProductNotLibrary { field, product })
    }

    pub(crate) fn dependency_target_unavailable(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
        target: BuildTarget,
    ) -> Self {
        Self::manifest_problem(
            path,
            ProjectManifestViolation::DependencyTargetUnavailable { field, product, target },
        )
    }

    pub(crate) fn tested_library_on_non_test_product(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        product: bray_diagnostics::DiagnosticSnippet,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::TestedLibraryOnNonTestProduct { field, product })
    }

    pub(crate) fn invalid_source_root(manifest: PathBuf, field: DiagnosticProjectManifestField, path: PathBuf) -> Self {
        Self::manifest_problem(manifest, ProjectManifestViolation::InvalidSourceRoot { field, path })
    }

    pub(crate) fn unreadable_source_root(
        manifest: PathBuf,
        field: DiagnosticProjectManifestField,
        path: PathBuf,
        error: &std::io::Error,
    ) -> Self {
        Self::manifest_problem(
            manifest,
            ProjectManifestViolation::UnreadableSourceRoot {
                field,
                path,
                error: DiagnosticIoErrorKind::from(error.kind()),
            },
        )
    }

    pub(crate) fn unreadable_package_path(
        manifest: PathBuf,
        field: DiagnosticProjectManifestField,
        path: PathBuf,
        error: &std::io::Error,
    ) -> Self {
        Self::manifest_problem(
            manifest,
            ProjectManifestViolation::UnreadablePackagePath {
                field,
                path,
                error: DiagnosticIoErrorKind::from(error.kind()),
            },
        )
    }

    pub(crate) fn source_symlink(manifest: PathBuf, field: DiagnosticProjectManifestField, path: PathBuf) -> Self {
        Self::manifest_problem(manifest, ProjectManifestViolation::SourceSymlink { field, path })
    }

    pub(crate) fn non_utf8_source_path(
        manifest: PathBuf,
        field: DiagnosticProjectManifestField,
        path: PathBuf,
    ) -> Self {
        Self::manifest_problem(manifest, ProjectManifestViolation::NonUtf8SourcePath { field, path })
    }

    pub(crate) fn dependency_cycle_package(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        package: PackageIdentity,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::DependencyCyclePackage { field, package })
    }

    pub(crate) fn dependency_cycle_product(
        path: PathBuf,
        field: DiagnosticProjectManifestField,
        product: ProductIdentity,
    ) -> Self {
        Self::manifest_problem(path, ProjectManifestViolation::DependencyCycleProduct { field, product })
    }

    /// Converts this project-boundary failure into a locale-neutral diagnostic.
    pub fn into_diagnostic(self) -> Diagnostic {
        match self {
            Self::Generator { path, generator, failure } => {
                Diagnostic::new(DiagnosticKind::ProjectGeneratorFailed, SeverityKind::Error)
                    .with_arg(DiagnosticArg::file_path(path))
                    .with_arg(DiagnosticArg::referenced_name(bray_diagnostics::DiagnosticName::of(&generator)))
                    .with_arg(DiagnosticArg::project_generator_failure(failure))
            }
            Self::ReadManifest { path, kind } => {
                Diagnostic::new(DiagnosticKind::ProjectManifestReadFailed, SeverityKind::Error)
                    .with_arg(DiagnosticArg::file_path(path))
                    .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::from(kind)))
            }
            Self::ParseManifest { path, kind, line, column } => {
                Diagnostic::new(DiagnosticKind::ProjectManifestParseFailed, SeverityKind::Error)
                    .with_arg(DiagnosticArg::file_path(path))
                    .with_arg(DiagnosticArg::document_parse_kind(kind))
                    .with_arg(DiagnosticArg::document_line(line))
                    .with_arg(DiagnosticArg::document_column(column))
            }
            Self::InvalidManifest { path, problem } => invalid_manifest_diagnostic(path, problem),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::path::PathBuf;

    use bray_diagnostics::{DiagnosticBag, DiagnosticDocumentParseKind, DiagnosticKind};

    use super::ProjectLoadError;

    #[test]
    fn project_load_errors_preserve_their_diagnostic_categories() {
        let manifest = PathBuf::from("bray-workspace.json");

        let read = diagnostic_bag(ProjectLoadError::ReadManifest { path: manifest.clone(), kind: ErrorKind::NotFound });

        bray_testing::assert_goal_state_diagnostic_kind(&read, DiagnosticKind::ProjectManifestReadFailed);

        let parse = diagnostic_bag(ProjectLoadError::ParseManifest {
            path: manifest.clone(),
            kind: DiagnosticDocumentParseKind::Syntax,
            line: 1,
            column: 2,
        });

        bray_testing::assert_goal_state_diagnostic_kind(&parse, DiagnosticKind::ProjectManifestParseFailed);
    }

    #[test]
    fn manifest_parse_failures_always_name_their_position() {
        let path = PathBuf::from("bray-workspace.json");

        let sources = [
            ("{", DiagnosticDocumentParseKind::UnexpectedEnd),
            ("{\"format\": 1,,}", DiagnosticDocumentParseKind::Syntax),
            ("{\"format\": \"one\"}", DiagnosticDocumentParseKind::Schema),
            ("{\"format\": 1}", DiagnosticDocumentParseKind::Schema),
            (
                "{\"format\": 1, \"output_root\": \"out\", \"targets\": [], \"packages\": [], \"extra\": 0}",
                DiagnosticDocumentParseKind::Schema,
            ),
            ("{\"format\": 1}\n{}", DiagnosticDocumentParseKind::Syntax),
        ];

        for (source, expected) in sources {
            let error = crate::canonicalize_workspace_manifest(source, &path)
                .expect_err("malformed manifest text must fail to decode");

            let ProjectLoadError::ParseManifest { kind, line, .. } = &error else {
                panic!("{source:?} must fail to parse: {error:?}");
            };

            assert_eq!(*kind, expected, "{source:?}");
            assert!(*line > 0, "{source:?}");

            bray_testing::assert_goal_state_diagnostic_kind(
                &diagnostic_bag(error),
                DiagnosticKind::ProjectManifestParseFailed,
            );
        }
    }

    fn diagnostic_bag(error: ProjectLoadError) -> DiagnosticBag {
        DiagnosticBag::single(error.into_diagnostic())
    }

    #[test]
    fn generator_load_failures_preserve_their_execution_cause() {
        let diagnostics = diagnostic_bag(ProjectLoadError::Generator {
            path: PathBuf::from("bray-package.json"),
            generator: crate::GeneratorIdentity {
                package: bray_symbols::PackageIdentity::try_new("sample")
                    .expect("fixture package identity must be valid"),
                name: std::sync::Arc::from("bindings"),
            },
            failure: bray_diagnostics::DiagnosticProjectGeneratorFailure::ExecutionFailed { code: Some(7) },
        });

        bray_testing::assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::ProjectGeneratorFailed);
    }
}
