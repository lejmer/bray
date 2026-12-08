use std::path::{Path, PathBuf};

use bray_diagnostics::{
    DiagnosticBag, DiagnosticIoErrorKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
};
use bray_project::ProjectProduct;
use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};
use bray_target::{NativeTarget, TargetIdentity, TargetOutputKind, TargetOutputName};

use super::graph::is_public_standard_library;
use super::traversal::ProjectCompiler;
use crate::tack::error::{operation_diagnostics, tool_execution_failure};
use crate::tack::model::{TackBuildConfiguration, TackInspection};
use crate::tack::progress::BuildProgressSession;
use crate::tack::tool::{Tool, ToolOutput, ToolRequest};

impl<'project> ProjectCompiler<'project> {
    pub(super) fn run_compiler(
        &self,
        product: &ProjectProduct,
        target: &TargetIdentity,
        action: CompilerAction,
        progress: Option<&BuildProgressSession<'_>>,
    ) -> Result<ToolOutput, DiagnosticBag> {
        let package = product.identity().package().as_str();

        if let Some(progress) = progress {
            progress.start_package(package);
        }

        let mut request = ToolRequest::new(Tool::Compiler, self.workspace_root);

        let runtime = action
            .requires_runtime(product)
            .then(|| self.toolchain.runtime_metadata(target));

        let uses_standard_library_source = self.graph.source_authority().is_standard_library();

        request
            .arg("--cpu-count")
            .arg(self.worker_count.to_string())
            .arg("--format")
            .arg(self.output_format.as_str())
            .arg("--package")
            .arg(product.identity().package().as_str())
            .arg("--source-package")
            .arg(source_package(product).as_str())
            .arg("--package-version")
            .arg(self.project_package(product.identity().package())?.version().to_string())
            .arg("--product")
            .arg(product.identity().name())
            .arg("--product-kind")
            .arg(product_kind_text(product.kind()))
            .arg("--target")
            .arg(target.as_str());

        if consumes_standard_library(product) {
            let root = self.toolchain.standard_library_root().into_os_string();

            let root_argument = if uses_standard_library_source {
                action.requires_runtime(product).then_some("--standard-library-root")
            } else {
                Some("--standard-library-root")
            };

            if let Some(root_argument) = root_argument {
                request.arg(root_argument).arg(root);
            }
        }

        if uses_standard_library_source {
            request.arg("--standard-library-source");
        }

        for binding in product.platform_services() {
            request
                .arg("--platform-service")
                .arg(format!("{}={}", binding.role().as_str(), binding.dotted_path()));
        }

        for input in &self.native_link_inputs {
            request.arg("--native-link-input").arg(input);
        }

        if let Some(profile) = self.profile {
            request.arg("--profile").arg(profile.mode().as_str());

            if let Some(output_directory) = profile.output_directory() {
                request.arg("--profile-output").arg(self.profile_report_path(
                    output_directory,
                    product,
                    target,
                    &action,
                )?);
            }
        }

        for dependency in self.dependencies(product, target, action.configuration())? {
            if let Some(companion) = dependency.native_implementation {
                request.arg("--native-implementation").arg(companion);
            }

            request
                .arg("--dependency-product")
                .arg(format!(
                    "{}/{}",
                    dependency.identity.package().as_str(),
                    dependency.identity.name()
                ))
                .arg("--dependency-interface")
                .arg(dependency.interface.into_os_string())
                .arg("--dependency-implementation")
                .arg(dependency.implementation.into_os_string());
        }

        if let Some(digest) = action.expected_source_digest() {
            let digest = serde_json::to_string(&digest)
                .unwrap_or_else(|error| panic!("source input digest must serialize: {error:?}"));

            request.arg("--expected-source-digest").arg(digest);
        }

        action.add_arguments(&mut request, product, runtime, self.linker_map);

        request.args(
            product
                .sources()
                .iter()
                .map(|source| source.beneath(self.workspace_root).into_os_string()),
        );

        let output = self
            .executor
            .capture(request)
            .map(|output| output.with_subject(product.identity().clone()))
            .map_err(|error| {
                operation_diagnostics(tool_execution_failure(DiagnosticProjectOperation::CompilerProcess, error))
            });

        if let Some(progress) = progress {
            progress.finish_package_work(package, 1, output.as_ref().is_ok_and(ToolOutput::success));
        }

        output
    }

    fn profile_report_path(
        &self,
        output_directory: &Path,
        product: &ProjectProduct,
        target: &TargetIdentity,
        action: &CompilerAction,
    ) -> Result<PathBuf, DiagnosticBag> {
        let output_directory = if output_directory.is_absolute() {
            output_directory.to_path_buf()
        } else {
            self.workspace_root.join(output_directory)
        };

        std::fs::create_dir_all(&output_directory).map_err(|error| {
            operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                operation: DiagnosticProjectOperation::CompilerProfileOutputDirectory,
                path: output_directory.clone(),
                error: DiagnosticIoErrorKind::from(error.kind()),
            })
        })?;

        Ok(output_directory.join(format!(
            "{}-{}-{}-{}.json",
            product.identity().package().as_str(),
            product.identity().name(),
            target.as_str(),
            action.profile_name(),
        )))
    }
    fn dependencies(
        &self,
        product: &ProjectProduct,
        target: &TargetIdentity,
        configuration: Option<TackBuildConfiguration>,
    ) -> Result<Vec<DependencyArtifact>, DiagnosticBag> {
        self.transitive_dependencies(product, target)?
            .into_iter()
            .map(|identity| self.dependency_artifact(identity, target, configuration))
            .collect()
    }

    fn dependency_artifact(
        &self,
        identity: ProductIdentity,
        target: &TargetIdentity,
        configuration: Option<TackBuildConfiguration>,
    ) -> Result<DependencyArtifact, DiagnosticBag> {
        let key = (identity.clone(), target.clone());

        let path = self
            .interfaces
            .get(&key)
            .filter(|entry| entry.configuration == configuration)
            .unwrap_or_else(|| {
                panic!(
                    "validated project MissingResult contract failed: {:?}",
                    DiagnosticProjectOperation::DependencyInterface
                )
            });

        let native_implementation = if configuration.is_some()
            && self
                .project_product_by_identity(&identity)?
                .outputs()
                .contains(&TargetOutputKind::PackageNativeImplementation)
        {
            let name = TargetOutputName::for_native(
                NativeTarget::for_identity(target)
                    .expect("selected project target must be native")
                    .object_format(),
                TargetOutputKind::PackageNativeImplementation,
            )
            .file_name(identity.name())
            .expect("validated product name must form an artifact name");

            Some(path.path.with_file_name(name))
        } else {
            None
        };

        Ok(DependencyArtifact {
            identity,
            interface: path.path.clone(),
            implementation: path.path.with_extension("brayimpl"),
            native_implementation,
        })
    }
}

fn source_package(product: &ProjectProduct) -> PackageIdentity {
    if product.tested_library().is_none() {
        return product.identity().package().clone();
    }

    PackageIdentity::try_new(format!(
        "{}.tests.{}",
        product.identity().package().as_str(),
        product.identity().name()
    ))
    .expect("validated project product must form a nonempty source package identity")
}

fn consumes_standard_library(product: &ProjectProduct) -> bool {
    !is_public_standard_library(product.identity())
}
struct DependencyArtifact {
    identity: ProductIdentity,
    interface: PathBuf,
    implementation: PathBuf,
    native_implementation: Option<PathBuf>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "one action exists per compiler invocation and is never stored in a collection"
)]
pub(super) enum CompilerAction {
    Check {
        interface: Option<PathBuf>,
        expected_source_digest: Option<[u8; 32]>,
    },
    Build {
        output_root: PathBuf,
        output_directory: String,
        configuration: TackBuildConfiguration,
        test_catalog: bool,
        build_identity: Option<bray_emitter::ProductBuildIdentity>,
        expected_source_digest: Option<[u8; 32]>,
        inspections: Vec<TargetOutputKind>,
    },
    Inspect {
        inspection: TackInspection,
        source_id: u32,
        offset: Option<u32>,
        source: bool,
    },
}

impl CompilerAction {
    const fn configuration(&self) -> Option<TackBuildConfiguration> {
        match self {
            Self::Build { configuration, .. } => Some(*configuration),
            Self::Check { .. } | Self::Inspect { .. } => None,
        }
    }

    const fn profile_name(&self) -> &'static str {
        match self {
            Self::Check { .. } => "check",
            Self::Build { .. } => "build",
            Self::Inspect { .. } => "inspect",
        }
    }

    fn requires_runtime(&self, product: &ProjectProduct) -> bool {
        matches!(self, Self::Build { .. })
            && (matches!(product.kind(), ProductKind::Executable | ProductKind::Test)
                || product.outputs().contains(&TargetOutputKind::SharedLibrary))
    }

    const fn expected_source_digest(&self) -> Option<[u8; 32]> {
        match self {
            Self::Check { expected_source_digest, .. } | Self::Build { expected_source_digest, .. } => {
                *expected_source_digest
            }
            Self::Inspect { .. } => None,
        }
    }

    fn add_arguments(
        self,
        request: &mut ToolRequest,
        product: &ProjectProduct,
        runtime: Option<PathBuf>,
        linker_map: bool,
    ) {
        match self {
            Self::Check { interface, .. } => {
                request.arg("check");

                if let Some(interface) = interface {
                    request.arg("--emit-interface").arg(interface.into_os_string());
                }
            }
            Self::Build {
                output_root,
                output_directory,
                configuration,
                test_catalog,
                build_identity,
                expected_source_digest: _,
                inspections,
            } => {
                request.arg("build");

                if linker_map
                    && product
                        .outputs()
                        .iter()
                        .any(|kind| matches!(kind, TargetOutputKind::Executable | TargetOutputKind::SharedLibrary))
                {
                    request.arg("--linker-map-output").arg(
                        output_root
                            .join(&output_directory)
                            .join(format!("{}.map", product.identity().name())),
                    );
                }

                request
                    .arg("--output")
                    .arg(output_root.into_os_string())
                    .arg("--managed-output-directory")
                    .arg(output_directory);

                if configuration == TackBuildConfiguration::Release {
                    request.arg("--release");
                }

                if let Some(runtime) = runtime {
                    request.arg("--runtime-artifact").arg(runtime.into_os_string());
                }

                if test_catalog {
                    request.arg("--test-catalog");
                }

                if let Some(identity) = build_identity {
                    let identity = serde_json::to_string(&identity)
                        .unwrap_or_else(|error| panic!("reusable build identity must serialize: {error:?}"));

                    request.arg("--build-identity").arg(identity);
                }

                for kind in product.outputs() {
                    request.arg("--artifact").arg(artifact_text(*kind));
                }

                for kind in inspections {
                    request.arg("--inspect").arg(artifact_text(kind));
                }
            }
            Self::Inspect { inspection, source_id, offset, source } => {
                request.arg("inspect").arg(inspection.command_text());

                if matches!(
                    inspection,
                    TackInspection::Bound | TackInspection::Lowered | TackInspection::Mir
                ) {
                    request.arg("--source-id").arg(source_id.to_string());

                    if let Some(offset) = offset {
                        request.arg("--offset").arg(offset.to_string());
                    }
                }

                if source && inspection == TackInspection::Mir {
                    request.arg("--source");
                }
            }
        }
    }
}

fn product_kind_text(kind: ProductKind) -> &'static str {
    match kind {
        ProductKind::Executable => "executable",
        ProductKind::Library => "library",
        ProductKind::Test => "test",
    }
}

fn artifact_text(kind: TargetOutputKind) -> &'static str {
    match kind {
        TargetOutputKind::Assembly => "assembly",
        TargetOutputKind::BackendIr => "backend-ir",
        TargetOutputKind::UnoptimizedBackendIr => "unoptimized-backend-ir",
        TargetOutputKind::BackendBitcode => "backend-bitcode",
        TargetOutputKind::RelocatableObject => "relocatable-object",
        TargetOutputKind::ExecutableModule => "executable-module",
        TargetOutputKind::DebugCompanion => "debug-companion",
        TargetOutputKind::PackageInterface => "package-interface",
        TargetOutputKind::PackageImplementation => "package-implementation",
        TargetOutputKind::PackageNativeImplementation => "package-native-implementation",
        TargetOutputKind::DependencyMetadata => "dependency-metadata",
        TargetOutputKind::TestCatalog => "test-catalog",
        TargetOutputKind::Executable => "executable",
        TargetOutputKind::StaticLibrary => "static-library",
        TargetOutputKind::SharedLibrary => "shared-library",
        TargetOutputKind::LinkedCompanion => "linked-companion",
    }
}
