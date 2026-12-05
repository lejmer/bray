use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct CargoMetadata {
    packages: Vec<PackageDependencies>,
}

impl CargoMetadata {
    pub(super) fn load(root: &Path) -> Result<Self, String> {
        let mut command = Command::new("cargo");

        // Inspect declarations on every target without resolving or downloading dependencies.
        command.current_dir(root).args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ]);

        let output = xtask::command::require_success(command, "inspect readiness dependencies")?;

        let mut metadata: Self = serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("could not decode readiness dependencies: {error}"))?;

        for package in &mut metadata.packages {
            package.manifest_path = package.manifest_path.canonicalize().map_err(|error| {
                format!(
                    "could not resolve readiness manifest {}: {error}",
                    package.manifest_path.display()
                )
            })?;

            for target in &mut package.targets {
                target.src_path = target.src_path.canonicalize().map_err(|error| {
                    format!(
                        "could not resolve readiness target {} at {}: {error}",
                        target.name,
                        target.src_path.display()
                    )
                })?;
            }
        }

        Ok(metadata)
    }

    /// Returns the workspace packages with a production dependency on `name`.
    pub(super) fn production_dependents(&self, name: &str) -> BTreeSet<&str> {
        self.packages
            .iter()
            .filter(|package| package.contains_production(name))
            .map(|package| package.name.as_str())
            .collect()
    }

    pub(super) fn package(&self, manifest: &Path) -> Result<&PackageDependencies, String> {
        self.packages
            .iter()
            .find(|package| package.manifest_path == manifest)
            .ok_or_else(|| {
                format!(
                    "could not find readiness dependencies for {}",
                    manifest.display()
                )
            })
    }
}

#[derive(Deserialize)]
pub(super) struct PackageDependencies {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
    targets: Vec<CargoTarget>,
}

#[derive(Deserialize)]
pub(super) struct CargoTarget {
    pub(super) name: String,
    pub(super) kind: Vec<String>,
    pub(super) src_path: PathBuf,
    pub(super) test: bool,
}

impl PackageDependencies {
    pub(super) fn targets(&self) -> &[CargoTarget] {
        &self.targets
    }

    // Build dependencies also belong to the production boundary, even on another target.
    pub(super) fn contains_production(&self, name: &str) -> bool {
        self.dependencies.iter().any(|dependency| {
            dependency.name == name && dependency.kind != Some(DependencyKind::Dev)
        })
    }

    pub(super) fn contains_normal(&self, name: &str) -> bool {
        self.dependencies
            .iter()
            .any(|dependency| dependency.name == name && dependency.kind.is_none())
    }
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    kind: Option<DependencyKind>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum DependencyKind {
    Dev,
    Build,
}

#[cfg(test)]
mod tests {
    use super::super::workspace::dependency_workspace;

    #[test]
    fn command_packages_depend_only_on_their_owned_driver() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize().expect("resolve the repository root");

        let metadata = super::CargoMetadata::load(&root).expect("read workspace dependency declarations");

        for (name, required, forbidden) in [
            ("bray", Some("bray-tooling"), &["bray-compilation", "bray-formatter", "bray-lsp"][..]),
            ("brayc", Some("bray-driver"), &["bray-tooling"][..]),
            ("brayfmt", Some("bray-formatter"), &["bray-compilation", "bray-driver", "bray"][..]),
            ("bray-driver", Some("bray-tooling"), &["bray"][..]),
            ("bray-tooling", None, &["bray", "bray-driver"][..]),
        ] {
            let package = metadata.package(&root.join("crates").join(name).join("Cargo.toml"))
                .unwrap_or_else(|error| panic!("load {name} metadata: {error}"));

            if let Some(required) = required {
                assert!(package.contains_normal(required), "{name} must depend on {required}");
            }

            if name == "bray" {
                assert!(!package.contains_normal("bray-driver"), "bray-driver is a development dependency");
            }

            for forbidden in forbidden {
                assert!(package.dependencies.iter().all(|dependency| dependency.name != *forbidden),
                    "unexpected {name} dependency on {forbidden}");
            }
        }
    }

    #[test]
    fn cargo_dependency_identity_ignores_text_and_preserves_declaration_kinds() {
        let (_directory, workspace) = dependency_workspace(&[(
            "boundary",
            r#"
            [package.metadata.readiness]
            note = "bray-checker"

            [dev-dependencies]
            bray-checker = "1"

            [target.'cfg(windows)'.dev-dependencies]
            bray-bound-tree = "1"

            [dependencies]
            mir.workspace = true
            bray-checker-support = "1"
            checker = { package = "bray-binder", version = "1", optional = true }

            [build-dependencies]
            bray-parser = "1"

            [target.'cfg(windows)'.dependencies]
            syntax = { package = "bray-syntax", version = "1" }

            [target.'cfg(windows)'.build-dependencies]
            bray-source = "1"
        "#,
        )]);

        let dependencies = workspace
            .package_dependencies("crates/boundary/Cargo.toml")
            .expect("package dependencies");

        assert!(!dependencies.contains_production("bray-checker"));
        assert!(!dependencies.contains_production("bray-bound-tree"));
        assert!(!dependencies.contains_production("mir"));
        assert!(!dependencies.contains_production("checker"));
        assert!(dependencies.contains_normal("bray-ir"));
        assert!(dependencies.contains_normal("bray-checker-support"));
        assert!(dependencies.contains_normal("bray-binder"));
        assert!(dependencies.contains_normal("bray-syntax"));
        assert!(dependencies.contains_production("bray-parser"));
        assert!(dependencies.contains_production("bray-source"));
        assert!(!dependencies.contains_normal("bray-parser"));
        assert!(!dependencies.contains_normal("bray-source"));
    }

    #[test]
    fn cargo_target_sources_share_the_resolved_workspace_root() {
        let (directory, workspace) = dependency_workspace(&[("boundary", "")]);

        let root = directory
            .path()
            .canonicalize()
            .expect("resolved workspace root");

        let package = workspace
            .package_dependencies("crates/boundary/Cargo.toml")
            .expect("package dependencies");

        let [target] = package.targets() else {
            panic!("fixture package must have exactly one library target");
        };

        assert_eq!(
            target
                .src_path
                .strip_prefix(&root)
                .expect("target belongs to the resolved workspace"),
            std::path::Path::new("crates/boundary/src/lib.rs")
        );
    }

    #[test]
    fn missing_package_dependencies_fail_instead_of_accepting_an_empty_boundary() {
        let (_directory, workspace) = dependency_workspace(&[("boundary", "")]);

        assert!(
            workspace
                .package_dependencies("crates/missing/Cargo.toml")
                .is_err()
        );
    }
}
