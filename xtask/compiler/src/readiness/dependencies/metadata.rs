use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

#[derive(Deserialize)]
pub(in crate::readiness) struct CargoMetadata {
    #[serde(skip)]
    root: PathBuf,
    packages: Vec<PackageDependencies>,
}

impl CargoMetadata {
    pub(in crate::readiness) fn load(root: &Path) -> Result<Self, String> {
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

        metadata.root = root.to_owned();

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

    /// Returns whether a workspace package lives under `crates/`, the compiler crate directory.
    pub(in crate::readiness) fn is_compiler_crate(&self, name: &str) -> bool {
        let crates = self.root.join("crates");

        self.packages
            .iter()
            .any(|package| package.name == name && package.manifest_path.starts_with(&crates))
    }

    pub(in crate::readiness) fn is_workspace_package(&self, name: &str) -> bool {
        self.packages.iter().any(|package| package.name == name)
    }

    /// Returns the workspace packages with a production dependency on the named package.
    pub(in crate::readiness) fn production_dependents<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        self.packages
            .iter()
            .filter(move |package| package.contains_production(name))
            .map(|package| package.name.as_str())
    }

    /// Returns the named workspace packages and every workspace package they reach through production dependencies.
    pub(in crate::readiness) fn production_closure(&self, roots: &[&str]) -> BTreeSet<String> {
        let mut closure = BTreeSet::new();
        let mut pending = roots.iter().map(|root| (*root).to_owned()).collect::<Vec<_>>();

        while let Some(name) = pending.pop() {
            if !closure.insert(name.clone()) {
                continue;
            }

            for package in self.packages.iter().filter(|package| package.name == name) {
                pending.extend(
                    package
                        .production()
                        .filter(|dependency| self.is_workspace_package(dependency))
                        .map(str::to_owned),
                );
            }
        }

        closure
    }

    pub(in crate::readiness) fn package(&self, manifest: &Path) -> Result<&PackageDependencies, String> {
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
pub(in crate::readiness) struct PackageDependencies {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
    targets: Vec<CargoTarget>,
}

#[derive(Deserialize)]
pub(in crate::readiness) struct CargoTarget {
    pub(in crate::readiness) name: String,
    pub(in crate::readiness) kind: Vec<String>,
    pub(in crate::readiness) src_path: PathBuf,
    pub(in crate::readiness) test: bool,
}

impl PackageDependencies {
    pub(in crate::readiness) fn name(&self) -> &str {
        &self.name
    }

    pub(in crate::readiness) fn targets(&self) -> &[CargoTarget] {
        &self.targets
    }

    // Build dependencies also belong to the production boundary, even on another target.
    pub(in crate::readiness) fn contains_production(&self, name: &str) -> bool {
        self.production().any(|dependency| dependency == name)
    }

    /// Returns the package identities of normal and build dependencies on every target.
    pub(in crate::readiness) fn production(&self) -> impl Iterator<Item = &str> {
        self.dependencies
            .iter()
            .filter(|dependency| dependency.kind != Some(DependencyKind::Dev))
            .map(|dependency| dependency.name.as_str())
    }

    pub(in crate::readiness) fn contains_normal(&self, name: &str) -> bool {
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
    use super::super::super::workspace::dependency_workspace;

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
