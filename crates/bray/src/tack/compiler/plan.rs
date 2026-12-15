use std::collections::BTreeSet;
use std::path::Path;

use bray_diagnostics::{DiagnosticBag, DiagnosticProjectCommandFailure, DiagnosticProjectOperation};
use bray_project::ProjectProduct;
use bray_symbols::ProductIdentity;
use bray_target::TargetIdentity;

use super::traversal::ProjectCompiler;
use crate::tack::error::operation_diagnostics;
use crate::tack::model::TackBuildConfiguration;
use crate::tack::progress::{BuildProgressAction, BuildProgressPackage, BuildProgressPlan};
use crate::tack::project::PlannedProduct;

impl<'project> ProjectCompiler<'project> {
    pub(crate) fn build_progress_plan(
        &self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
    ) -> Result<BuildProgressPlan, DiagnosticBag> {
        self.build_progress_plan_with_evidence(planned, configuration, None)
    }

    pub(crate) fn test_build_progress_plan(
        &self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
    ) -> Result<(BuildProgressPlan, crate::tack::identity::TestProductBuildEvidence), DiagnosticBag> {
        let product = self.project_product(planned)?;
        let products = self.reusable_test_products(product, planned.target())?;

        let evidence = crate::tack::identity::test_product_build_evidence(
            self.workspace_root,
            self.graph,
            &products,
            planned.target(),
            configuration,
            &self.native_link_inputs,
            self.toolchain,
            self.executor,
        )?;

        let plan = self.build_progress_plan_with_evidence(planned, configuration, Some(&evidence))?;

        Ok((plan, evidence))
    }

    fn build_progress_plan_with_evidence(
        &self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
        evidence: Option<&crate::tack::identity::TestProductBuildEvidence>,
    ) -> Result<BuildProgressPlan, DiagnosticBag> {
        let product = self.project_product(planned)?;
        let dependencies = bray_tooling::product_dependencies(self.graph, product, planned.target());

        let output_directory = self.output_directory(product.identity(), planned.target_name(), configuration);

        let executable = self.executable_path(&output_directory, product, planned.target())?;

        let artifact = executable
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| product.identity().name().to_owned());

        let packages = self.progress_packages(product, planned.target(), &dependencies, evidence, configuration)?;

        let product_identity = format!("{}/{}", product.identity().package().as_str(), product.identity().name());

        Ok(BuildProgressPlan::new(
            product_identity,
            configuration,
            artifact,
            display_path(&output_directory, self.workspace_root),
            executable
                .as_deref()
                .map(|path| display_path(path, self.workspace_root))
                .unwrap_or_else(|| display_path(&output_directory, self.workspace_root)),
            packages,
        )
        .with_inspections(
            self.inspections
                .iter()
                .map(|&kind| bray_emitter::ArtifactKind::from(kind))
                .collect(),
        ))
    }

    pub(crate) fn test_product_identity(
        &self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
    ) -> Result<bray_emitter::ProductBuildIdentity, DiagnosticBag> {
        let product = self.project_product(planned)?;
        let products = self.reusable_test_products(product, planned.target())?;

        crate::tack::identity::test_product_build_evidence(
            self.workspace_root,
            self.graph,
            &products,
            planned.target(),
            configuration,
            &self.native_link_inputs,
            self.toolchain,
            self.executor,
        )
        .map(crate::tack::identity::TestProductBuildEvidence::into_identity)
    }

    fn progress_packages(
        &self,
        product: &ProjectProduct,
        target: &TargetIdentity,
        dependencies: &BTreeSet<ProductIdentity>,
        evidence: Option<&crate::tack::identity::TestProductBuildEvidence>,
        configuration: TackBuildConfiguration,
    ) -> Result<Vec<BuildProgressPackage>, DiagnosticBag> {
        let mut packages = Vec::new();

        for package in self.graph.packages() {
            let mut units = 0_u64;
            let mut action = BuildProgressAction::CheckInterface;

            for candidate in package.products() {
                let is_root = candidate.identity() == product.identity();

                let is_pending_dependency = dependencies.contains(candidate.identity())
                    && !self.interface_matches(candidate.identity(), target, evidence, Some(configuration));

                if !is_root && !is_pending_dependency {
                    continue;
                }

                units = units.checked_add(1).ok_or_else(|| {
                    operation_diagnostics(DiagnosticProjectCommandFailure::CapacityExceeded(
                        DiagnosticProjectOperation::WorkflowUnitCount,
                    ))
                })?;

                if is_root || is_pending_dependency {
                    action = BuildProgressAction::ProduceArtifacts;
                }
            }

            if units == 0 {
                continue;
            }

            packages.push(BuildProgressPackage::new(
                package.identity().as_str(),
                package.path().as_str(),
                units,
                action,
            ));
        }

        Ok(packages)
    }
}

fn display_path(path: &Path, workspace_root: &Path) -> String {
    path.strip_prefix(workspace_root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}
