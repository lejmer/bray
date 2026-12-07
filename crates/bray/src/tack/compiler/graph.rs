use std::collections::BTreeSet;

use bray_diagnostics::{DiagnosticBag, DiagnosticProjectSelectionProblem};
use bray_project::{ProjectPackage, ProjectProduct};
use bray_symbols::{PackageIdentity, ProductIdentity};
use bray_target::TargetIdentity;

use super::traversal::ProjectCompiler;
use crate::tack::error::selection_diagnostics;
use crate::tack::project::PlannedProduct;

impl<'project> ProjectCompiler<'project> {
    pub(super) fn transitive_dependencies(
        &self,
        product: &ProjectProduct,
        target: &TargetIdentity,
    ) -> Result<BTreeSet<ProductIdentity>, DiagnosticBag> {
        let mut dependencies = BTreeSet::new();

        let mut pending = self.direct_dependencies(product, target)?;

        while let Some(identity) = pending.pop() {
            if !dependencies.insert(identity.clone()) {
                continue;
            }

            let package = self.project_package(identity.package())?;

            let product = package
                .products()
                .iter()
                .find(|product| product.identity() == &identity)
                .ok_or_else(|| {
                    selection_diagnostics(DiagnosticProjectSelectionProblem::NoMatchingProduct(
                        bray_diagnostics::DiagnosticSnippet::of(&identity.local_name()),
                    ))
                })?;

            pending.extend(self.direct_dependencies(product, target)?);
        }

        Ok(dependencies)
    }

    pub(super) fn reusable_test_products(
        &self,
        product: &ProjectProduct,
        target: &TargetIdentity,
    ) -> Result<Vec<ProjectProduct>, DiagnosticBag> {
        let mut identities = self.transitive_dependencies(product, target)?;

        identities.insert(product.identity().clone());

        identities
            .iter()
            .map(|identity| self.project_product_by_identity(identity).cloned())
            .collect()
    }
    pub(super) fn direct_dependencies(
        &self,
        product: &ProjectProduct,
        target: &TargetIdentity,
    ) -> Result<Vec<ProductIdentity>, DiagnosticBag> {
        let uses_standard_library_source = self.graph.source_authority().is_standard_library();

        let mut dependencies = product
            .dependencies()
            .iter()
            .filter(|dependency| dependency.is_active_for(target))
            .map(|dependency| dependency.product().clone())
            .collect::<BTreeSet<_>>();

        dependencies.extend(
            product
                .tested_library()
                .filter(|library| uses_standard_library_source || !is_public_standard_library(library))
                .cloned(),
        );

        Ok(dependencies.into_iter().collect())
    }

    pub(super) fn project_product(&self, planned: &PlannedProduct) -> Result<&ProjectProduct, DiagnosticBag> {
        let package = self.project_package(planned.package())?;

        package
            .products()
            .iter()
            .find(|product| product.identity().name() == planned.product_name())
            .ok_or_else(|| {
                selection_diagnostics(DiagnosticProjectSelectionProblem::NoMatchingProduct(
                    bray_diagnostics::DiagnosticSnippet::of(&planned.product_identity().local_name()),
                ))
            })
    }

    pub(super) fn project_product_by_identity(
        &self,
        identity: &ProductIdentity,
    ) -> Result<&ProjectProduct, DiagnosticBag> {
        let package = self.project_package(identity.package())?;

        package
            .products()
            .iter()
            .find(|product| product.identity() == identity)
            .ok_or_else(|| {
                selection_diagnostics(DiagnosticProjectSelectionProblem::NoMatchingProduct(
                    bray_diagnostics::DiagnosticSnippet::of(&identity.local_name()),
                ))
            })
    }

    pub(super) fn project_package(&self, identity: &PackageIdentity) -> Result<&ProjectPackage, DiagnosticBag> {
        self.graph.package(identity).ok_or_else(|| {
            selection_diagnostics(DiagnosticProjectSelectionProblem::UnknownPackage(
                bray_diagnostics::DiagnosticSnippet::of(identity),
            ))
        })
    }
}

pub(super) fn is_public_standard_library(product: &ProductIdentity) -> bool {
    product.package().as_str() == bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY
        && product.name() == bray_standard_library::PUBLIC_STANDARD_LIBRARY_PRODUCT_IDENTITY
}
