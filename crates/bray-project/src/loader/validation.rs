use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::manifest::ProjectDocumentText;
use crate::{ProjectLoadError, ProjectPath};
use bray_diagnostics::{DiagnosticProjectManifestField, DiagnosticSnippet};
use bray_standard_library::PackageSourceAuthority;
use bray_symbols::PackageIdentity;

pub(super) fn read_manifest_source(path: &Path) -> Result<String, ProjectLoadError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| ProjectLoadError::ReadManifest {
            path: path.to_path_buf(),
            kind: error.kind(),
        })?;

    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ProjectLoadError::invalid_path(
            path.to_path_buf(),
            DiagnosticProjectManifestField::ManifestPath,
            path.to_path_buf(),
        ));
    }

    std::fs::read_to_string(path).map_err(|error| ProjectLoadError::ReadManifest {
        path: path.to_path_buf(),
        kind: error.kind(),
    })
}

pub(super) fn require_owned_package_path(
    workspace_root: &Path,
    package_path: &ProjectPath,
    workspace_manifest_path: &Path,
) -> Result<(), ProjectLoadError> {
    if package_path.as_str() == "." {
        return Ok(());
    }

    let mut current = workspace_root.to_path_buf();

    for component in package_path.as_str().split('/') {
        current.push(component);

        let metadata = std::fs::symlink_metadata(&current).map_err(|_| {
            ProjectLoadError::invalid_path(
                workspace_manifest_path.to_path_buf(),
                DiagnosticProjectManifestField::WorkspacePackagePath,
                package_path.as_str().into(),
            )
        })?;

        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(ProjectLoadError::invalid_path(
                workspace_manifest_path.to_path_buf(),
                DiagnosticProjectManifestField::WorkspacePackagePath,
                package_path.as_str().into(),
            ));
        }
    }

    Ok(())
}

pub(super) fn project_path(
    value: &ProjectDocumentText,
    allow_workspace_root: bool,
    manifest_path: &Path,
    field: DiagnosticProjectManifestField,
) -> Result<ProjectPath, ProjectLoadError> {
    ProjectPath::try_new(Arc::<str>::from(value.as_str()), allow_workspace_root).ok_or_else(|| {
        ProjectLoadError::invalid_path(manifest_path.to_path_buf(), field, value.as_str().into())
    })
}

pub(super) fn local_name(
    value: &ProjectDocumentText,
    manifest_path: &Path,
    field: DiagnosticProjectManifestField,
) -> Result<Arc<str>, ProjectLoadError> {
    if is_local_name(value.as_str()) {
        return Ok(value.as_str().into());
    }

    Err(ProjectLoadError::invalid_name(
        manifest_path.to_path_buf(),
        field,
        DiagnosticSnippet::of(value),
    ))
}

pub(super) fn package_identity(
    value: &ProjectDocumentText,
    manifest_path: &Path,
    source_authority: PackageSourceAuthority,
    field: DiagnosticProjectManifestField,
) -> Result<PackageIdentity, ProjectLoadError> {
    let identity = has_valid_package_identity_syntax(value.as_str())
        .then(|| PackageIdentity::try_new(Arc::<str>::from(value.as_str())))
        .flatten();

    let Some(identity) = identity else {
        return Err(ProjectLoadError::invalid_name(
            manifest_path.to_path_buf(),
            field,
            DiagnosticSnippet::of(value),
        ));
    };

    if !source_authority.accepts(&identity) {
        return Err(match source_authority {
            PackageSourceAuthority::Ordinary => ProjectLoadError::reserved_package_identity(
                manifest_path.to_path_buf(),
                field,
                DiagnosticSnippet::of(value),
            ),
            PackageSourceAuthority::StandardLibrary => {
                ProjectLoadError::standard_library_package_identity_required(
                    manifest_path.to_path_buf(),
                    field,
                    DiagnosticSnippet::of(value),
                )
            }
        });
    }

    Ok(identity)
}

/// Returns whether a package identity is valid for ordinary project source.
pub fn is_valid_ordinary_package_identity(value: &str) -> bool {
    if !has_valid_package_identity_syntax(value) {
        return false;
    }

    PackageIdentity::try_new(Arc::<str>::from(value))
        .is_some_and(|identity| PackageSourceAuthority::Ordinary.accepts(&identity))
}

/// Validates local names and returns them sorted, rejecting duplicates.
pub(super) fn sorted_unique_names<'text>(
    values: &'text [ProjectDocumentText],
    manifest_path: &Path,
    field: DiagnosticProjectManifestField,
) -> Result<Vec<&'text ProjectDocumentText>, ProjectLoadError> {
    let mut values = values.iter().collect::<Vec<_>>();

    for value in &values {
        local_name(value, manifest_path, field)?;
    }

    values.sort_unstable();

    if let Some(pair) = values.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(ProjectLoadError::duplicate_selection(
            manifest_path.to_path_buf(),
            field,
            DiagnosticSnippet::of(pair[0]),
        ));
    }

    Ok(values)
}

pub(super) fn paths_overlap(first: &ProjectPath, second: &ProjectPath) -> bool {
    is_path_prefix(first.as_str(), second.as_str())
        || is_path_prefix(second.as_str(), first.as_str())
}

fn is_local_name(value: &str) -> bool {
    let mut characters = value.chars();

    matches!(characters.next(), Some('a'..='z'))
        && characters.all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '_' | '-')
        })
}

fn is_package_segment(value: &str) -> bool {
    is_local_name(value)
}

fn has_valid_package_identity_syntax(value: &str) -> bool {
    value.split('.').all(is_package_segment)
}

fn is_path_prefix(prefix: &str, path: &str) -> bool {
    prefix == path
        || prefix == "."
        || path
            .strip_prefix(prefix)
            .is_some_and(|remainder| remainder.starts_with('/'))
}

pub(super) fn manifest_path(package_root: &Path) -> PathBuf {
    package_root.join(crate::PACKAGE_MANIFEST_FILE_NAME)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use bray_diagnostics::DiagnosticProjectManifestField;
    use bray_standard_library::PackageSourceAuthority;

    use super::{
        is_valid_ordinary_package_identity, local_name, package_identity, paths_overlap,
        project_path,
    };

    fn text(value: &str) -> crate::manifest::ProjectDocumentText {
        serde_json::from_value(serde_json::Value::from(value))
            .expect("fixture text decodes as project document text")
    }

    #[test]
    fn names_have_one_canonical_ascii_spelling() {
        let manifest = Path::new("bray-package.json");

        let field = DiagnosticProjectManifestField::ProductIdentity;

        assert!(local_name(&text("native-test"), manifest, field).is_ok());
        assert!(local_name(&text("Native"), manifest, field).is_err());
        assert!(local_name(&text("9native"), manifest, field).is_err());

        assert!(
            package_identity(
                &text("example.math"),
                manifest,
                PackageSourceAuthority::Ordinary,
                DiagnosticProjectManifestField::PackageIdentity,
            )
            .is_ok()
        );

        assert!(
            package_identity(
                &text("example"),
                manifest,
                PackageSourceAuthority::Ordinary,
                DiagnosticProjectManifestField::PackageIdentity,
            )
            .is_ok()
        );

        assert!(
            package_identity(
                &text("example.math_core"),
                manifest,
                PackageSourceAuthority::Ordinary,
                DiagnosticProjectManifestField::PackageIdentity,
            )
            .is_ok()
        );

        assert!(is_valid_ordinary_package_identity("example.math"));
        assert!(is_valid_ordinary_package_identity("example.math_core"));
        assert!(is_valid_ordinary_package_identity("example"));
        assert!(!is_valid_ordinary_package_identity("std.io"));
    }

    #[test]
    fn overlap_uses_portable_component_boundaries() {
        let manifest = Path::new("bray-workspace.json");

        let field = DiagnosticProjectManifestField::SourceRootPath;

        let Ok(source) = project_path(&text("app/src"), false, manifest, field) else {
            panic!("test source path must be valid");
        };

        let Ok(nested) = project_path(&text("app/src/generated"), false, manifest, field)
        else {
            panic!("test nested path must be valid");
        };

        let Ok(sibling) = project_path(&text("app/src-old"), false, manifest, field) else {
            panic!("test sibling path must be valid");
        };

        assert!(paths_overlap(&source, &nested));
        assert!(!paths_overlap(&source, &sibling));
    }
}
