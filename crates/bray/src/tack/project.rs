use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bray_diagnostics::{DiagnosticBag, DiagnosticProjectSelectionProblem};
use bray_project::{PackageRole, ProjectGraph, ProjectPackage, ProjectProduct, ProjectTarget};
use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};
use bray_target::BuildTarget;
use bray_tooling::CommandLineText;

use crate::tack::error::selection_diagnostics;
use crate::tack::model::TackSelection;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProductSelectionKind {
    Any,
    Executable,
    Test,
}

#[derive(Clone, Debug)]
pub(crate) struct PlannedProduct {
    product: ProductIdentity,
    target_name: String,
    target: BuildTarget,
}

impl PlannedProduct {
    pub(crate) const fn package(&self) -> &PackageIdentity {
        self.product.package()
    }

    pub(crate) fn product_name(&self) -> &str {
        self.product.name()
    }

    pub(crate) const fn product_identity(&self) -> &ProductIdentity {
        &self.product
    }

    pub(crate) fn target_name(&self) -> &str {
        &self.target_name
    }

    pub(crate) const fn target(&self) -> BuildTarget {
        self.target
    }
}

pub(crate) fn select_products(
    graph: &ProjectGraph,
    selection: &TackSelection,
    kind: ProductSelectionKind,
    require_one: bool,
) -> Result<Vec<PlannedProduct>, DiagnosticBag> {
    let packages = select_packages(graph, selection.package.as_ref())?;
    let selected_target = select_target(graph, selection.target.as_ref())?;
    let mut products = Vec::new();

    for package in packages {
        for product in package.products() {
            if !product_matches(product, selection.product.as_ref(), kind) {
                continue;
            }

            let planned = product_targets(graph, product, selected_target)?;

            // Test results name the test product but not its target.
            if kind == ProductSelectionKind::Test && planned.len() > 1 {
                return Err(selection_diagnostics(DiagnosticProjectSelectionProblem::TestTargetAmbiguous {
                    product: bray_diagnostics::DiagnosticName::of(&product.identity().local_name()),
                    targets: planned
                        .iter()
                        .filter_map(|planned| {
                            graph.targets().iter().find(|target| target.name() == planned.target_name())
                        })
                        .map(bray_diagnostics::DiagnosticName::of)
                        .collect(),
                }));
            }

            products.extend(planned);
        }
    }

    if products.is_empty() {
        return Err(selection_diagnostics(DiagnosticProjectSelectionProblem::NoMatchingSelection {
            package: selection.package.as_ref().map(bray_diagnostics::DiagnosticSnippet::of),
            product: selection.product.as_ref().map(bray_diagnostics::DiagnosticSnippet::of),
            target: selection.target.as_ref().map(bray_diagnostics::DiagnosticSnippet::of),
        }));
    }

    if require_one && products.len() != 1 {
        return Err(selection_diagnostics(
            DiagnosticProjectSelectionProblem::SingleProductRequired {
                actual: products.len().try_into().unwrap_or(u32::MAX),
            },
        ));
    }

    Ok(products)
}

pub(crate) fn root_source_files(graph: &ProjectGraph, workspace_root: &Path) -> Vec<PathBuf> {
    let mut files = BTreeSet::new();

    for package in graph.packages().iter().filter(|package| package.role() == PackageRole::Root) {
        for source_root in package.source_roots() {
            files.extend(source_root.sources().iter().map(|source| source.beneath(workspace_root)));
        }
    }

    files.into_iter().collect()
}

fn select_packages<'graph>(
    graph: &'graph ProjectGraph,
    selected: Option<&CommandLineText>,
) -> Result<Vec<&'graph ProjectPackage>, DiagnosticBag> {
    let Some(selected) = selected else {
        return Ok(graph
            .packages()
            .iter()
            .filter(|package| package.role() == PackageRole::Root)
            .collect());
    };

    let Some(identity) = PackageIdentity::try_new(selected.as_str()) else {
        return Err(selection_diagnostics(
            DiagnosticProjectSelectionProblem::InvalidPackageSelector(bray_diagnostics::DiagnosticSnippet::of(
                selected,
            )),
        ));
    };

    let Some(package) = graph.package(&identity) else {
        return Err(selection_diagnostics(DiagnosticProjectSelectionProblem::UnknownPackage(
            bray_diagnostics::DiagnosticSnippet::of(selected),
        )));
    };

    Ok(vec![package])
}

pub(crate) fn select_target<'graph>(
    graph: &'graph ProjectGraph,
    selected: Option<&CommandLineText>,
) -> Result<Option<&'graph ProjectTarget>, DiagnosticBag> {
    let Some(selected) = selected else {
        return Ok(None);
    };

    graph
        .targets()
        .iter()
        .find(|target| target.name() == selected.as_str())
        .map(Some)
        .ok_or_else(|| {
            selection_diagnostics(DiagnosticProjectSelectionProblem::UnknownTarget(
                bray_diagnostics::DiagnosticSnippet::of(selected),
            ))
        })
}

fn product_matches(product: &ProjectProduct, selected: Option<&CommandLineText>, kind: ProductSelectionKind) -> bool {
    selected.is_none_or(|name| product.identity().name() == name.as_str())
        && match kind {
            ProductSelectionKind::Any => true,
            ProductSelectionKind::Executable => product.kind() == ProductKind::Executable,
            ProductSelectionKind::Test => product.kind() == ProductKind::Test,
        }
}

fn product_targets(
    graph: &ProjectGraph,
    product: &ProjectProduct,
    selected: Option<&ProjectTarget>,
) -> Result<Vec<PlannedProduct>, DiagnosticBag> {
    let targets = match selected {
        Some(target) if product.targets().contains(&target.selection()) => vec![target],
        Some(target) => {
            return Err(selection_diagnostics(
                DiagnosticProjectSelectionProblem::ProductTargetUnavailable {
                    product: bray_diagnostics::DiagnosticName::of(&product.identity().local_name()),
                    target: bray_diagnostics::DiagnosticName::of(target),
                },
            ));
        }
        None => product
            .targets()
            .iter()
            .map(|selection| {
                graph
                    .targets()
                    .iter()
                    .find(|target| target.selection() == *selection)
                    .ok_or_else(|| {
                        selection_diagnostics(DiagnosticProjectSelectionProblem::UnknownTarget(
                            bray_diagnostics::DiagnosticSnippet::of(selection),
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?,
    };

    Ok(targets
        .into_iter()
        .map(|target| PlannedProduct {
            product: product.identity().clone(),
            target_name: target.name().to_owned(),
            target: target.selection(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use bray_project::load_project_graph;

    use super::{ProductSelectionKind, select_products};
    use crate::tack::model::TackSelection;
    use crate::test_support::ProjectWorkspace;

    #[test]
    fn selections_default_to_root_products_and_manifest_targets() {
        let workspace = ProjectWorkspace::basic();

        let graph =
            load_project_graph(workspace.path()).unwrap_or_else(|error| panic!("workspace should load: {error:?}"));

        let products = select_products(&graph, &TackSelection::default(), ProductSelectionKind::Any, false)
            .unwrap_or_else(|error| panic!("default selection should resolve: {error:?}"));

        assert_eq!(products.len(), 1);
        assert_eq!(products[0].package().as_str(), "example.application");
        assert_eq!(products[0].product_name(), "application");
        assert_eq!(products[0].target_name(), "native");
    }

    #[test]
    fn selections_do_not_discover_parent_workspaces() {
        let workspace = ProjectWorkspace::basic();
        let nested = workspace.path().join("app");

        assert!(bray_project::load_project_graph(Path::new(&nested)).is_err());
    }
}
