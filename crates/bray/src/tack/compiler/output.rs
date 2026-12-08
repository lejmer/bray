use std::path::{Path, PathBuf};

use bray_diagnostics::{
    DiagnosticBag, DiagnosticIoErrorKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
    DiagnosticProjectSelectionProblem,
};
use bray_project::ProjectProduct;
use bray_symbols::ProductIdentity;
use bray_target::{NativeTarget, TargetIdentity, TargetOutputKind, TargetOutputName};

use super::traversal::ProjectCompiler;
use crate::tack::error::{operation_diagnostics, selection_diagnostics};
use crate::tack::model::TackBuildConfiguration;
use crate::tack::project::PlannedProduct;

impl<'project> ProjectCompiler<'project> {
    pub(super) fn output_directory(
        &self,
        product: &ProductIdentity,
        target_name: &str,
        configuration: TackBuildConfiguration,
    ) -> PathBuf {
        self.graph
            .output_root()
            .beneath(self.workspace_root)
            .join(self.relative_output_directory(product, target_name, configuration))
    }

    pub(crate) fn lock_published_product(
        &self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
    ) -> Result<bray_emitter::PublishedProductReadGuard, DiagnosticBag> {
        let product = self.project_product(planned)?;

        let (destination, relative) = self.managed_destination(product, planned, configuration)?;

        bray_emitter::lock_published_product(destination, product.identity())
            .map_err(|error| storage_diagnostics(error.into_storage_error(&PathBuf::from(relative))))
    }

    pub(crate) fn retain_test_product(
        &self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
    ) -> Result<bray_emitter::RetainedProductGeneration, DiagnosticBag> {
        let product = self.project_product(planned)?;

        let (destination, relative) = self.managed_destination(product, planned, configuration)?;

        bray_emitter::retain_published_generation(destination, product.identity(), &|| false)
            .map_err(|error| storage_diagnostics(error.into_storage_error(&PathBuf::from(relative))))
    }

    /// Begins private managed storage for running the planned test product's host.
    pub(crate) fn test_host_scratch(
        &self,
        planned: &PlannedProduct,
    ) -> Result<bray_emitter::ManagedOperation, DiagnosticBag> {
        let product = self.project_product(planned)?;
        let output_root = self.graph.output_root().beneath(self.workspace_root);

        bray_emitter::ManagedOperation::begin(&output_root, product.identity(), planned.target(), &|| false)
            .map_err(storage_diagnostics)
    }

    fn managed_destination(
        &self,
        product: &ProjectProduct,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
    ) -> Result<(bray_emitter::ManagedFilesystemDestination, String), DiagnosticBag> {
        let output_root = self.graph.output_root().beneath(self.workspace_root);

        let relative = self.relative_output_directory(product.identity(), planned.target_name(), configuration);

        let directory =
            bray_emitter::ManagedOutputDirectory::try_new(relative.replace('\\', "/")).ok_or_else(|| {
                operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                    operation: DiagnosticProjectOperation::ProductOutputDirectory,
                    path: PathBuf::from(&relative),
                    error: DiagnosticIoErrorKind::InvalidInput,
                })
            })?;

        Ok((
            bray_emitter::ManagedFilesystemDestination::new(output_root, directory),
            relative,
        ))
    }

    pub(super) fn relative_output_directory(
        &self,
        product: &ProductIdentity,
        target_name: &str,
        configuration: TackBuildConfiguration,
    ) -> String {
        format!(
            "{}/{}/{}",
            target_name,
            configuration.directory_name(),
            product.package().as_str()
        )
    }

    pub(super) fn executable_path(
        &self,
        output_directory: &Path,
        product: &ProjectProduct,
        target: &TargetIdentity,
    ) -> Result<Option<PathBuf>, DiagnosticBag> {
        if !product.outputs().contains(&TargetOutputKind::Executable) {
            return Ok(None);
        }

        let native = NativeTarget::for_identity(target).ok_or_else(|| {
            selection_diagnostics(DiagnosticProjectSelectionProblem::UnknownTarget(
                bray_diagnostics::DiagnosticSnippet::of(target),
            ))
        })?;

        let name = TargetOutputName::for_native(native.object_format(), TargetOutputKind::Executable)
            .file_name(product.identity().name())
            .unwrap_or_else(|| {
                panic!(
                    "validated project MissingResult contract failed: {:?}",
                    DiagnosticProjectOperation::ExecutableOutputName
                )
            });

        Ok(Some(output_directory.join(name)))
    }
}

pub(super) fn storage_diagnostics(error: bray_emitter::StorageError) -> DiagnosticBag {
    DiagnosticBag::single(
        error.into_diagnostic(bray_diagnostics::DiagnosticId::new(0), bray_diagnostics::SeverityKind::Error),
    )
}
