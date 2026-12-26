use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bray_diagnostics::{
    DiagnosticBag, DiagnosticIoErrorKind, DiagnosticProjectCommandFailure, DiagnosticProjectOperation,
    DiagnosticProjectSelectionProblem,
};
use bray_project::{ProjectGraph, ProjectProduct};
use bray_symbols::{ProductIdentity, ProductKind};
use bray_target::{BuildTarget, TargetOutputKind};
use bray_tooling::{MessageCatalogSelection, OutputFormat};

use super::invocation::CompilerAction;
use super::output::storage_diagnostics;
use crate::tack::error::{operation_diagnostics, selection_diagnostics};
use crate::tack::model::{TackBuildConfiguration, TackInspection, TackProfileConfiguration};
use crate::tack::progress::BuildProgressSession;
use crate::tack::project::PlannedProduct;
use crate::tack::tool::{ToolExecutor, ToolOutput};
use crate::tack::toolchain::Toolchain;

pub(crate) struct ProjectCompiler<'project> {
    pub(super) workspace_root: &'project Path,
    pub(super) graph: &'project ProjectGraph,
    pub(super) toolchain: &'project Toolchain,
    pub(super) worker_count: usize,
    pub(super) output_format: OutputFormat,
    pub(super) messages: MessageCatalogSelection,
    pub(super) profile: Option<&'project TackProfileConfiguration>,
    pub(super) native_link_inputs: Vec<String>,
    pub(super) linker_map: bool,
    pub(super) inspections: Vec<TargetOutputKind>,
    pub(super) executor: &'project dyn ToolExecutor,
    pub(super) interfaces: BTreeMap<(ProductIdentity, BuildTarget), CheckedInterface>,
}

pub(super) struct CheckedInterface {
    pub(super) path: PathBuf,
    source_input_digest: Option<[u8; 32]>,
    _operation: Option<bray_emitter::ManagedOperation>,
    pub(super) configuration: Option<TackBuildConfiguration>,
}

pub(crate) struct ProductBuild {
    outputs: Vec<ToolOutput>,
    executable: Option<PathBuf>,
}

impl ProductBuild {
    pub(crate) fn into_parts(self) -> (Vec<ToolOutput>, Option<PathBuf>) {
        (self.outputs, self.executable)
    }
}

impl<'project> ProjectCompiler<'project> {
    pub(crate) fn new(
        workspace_root: &'project Path,
        graph: &'project ProjectGraph,
        toolchain: &'project Toolchain,
        worker_count: usize,
        output_format: OutputFormat,
        profile: Option<&'project TackProfileConfiguration>,
        executor: &'project dyn ToolExecutor,
    ) -> Self {
        Self {
            workspace_root,
            graph,
            toolchain,
            worker_count,
            output_format,
            messages: MessageCatalogSelection::default(),
            profile,
            native_link_inputs: Vec::new(),
            linker_map: false,
            inspections: Vec::new(),
            executor,
            interfaces: BTreeMap::new(),
        }
    }

    pub(crate) const fn workspace_root(&self) -> &'project Path {
        self.workspace_root
    }

    pub(crate) const fn graph(&self) -> &'project ProjectGraph {
        self.graph
    }

    pub(crate) const fn worker_count(&self) -> usize {
        self.worker_count
    }

    pub(crate) const fn output_format(&self) -> OutputFormat {
        self.output_format
    }

    /// Selects the language in which each compiler reports text diagnostics.
    pub(crate) fn with_messages(mut self, messages: MessageCatalogSelection) -> Self {
        self.messages = messages;

        self
    }

    pub(crate) const fn with_linker_map(mut self, linker_map: bool) -> Self {
        self.linker_map = linker_map;

        self
    }

    /// Requests backend inspection artifacts for each selected product build.
    pub(crate) fn with_inspections(mut self, inspections: Vec<TargetOutputKind>) -> Self {
        self.inspections = inspections;

        self
    }

    pub(crate) fn with_native_link_inputs(mut self, native_link_inputs: Vec<String>) -> Self {
        self.native_link_inputs = canonical_native_link_inputs(native_link_inputs);

        self
    }

    /// Checks planned products. Their dependencies are prepared in plan order,
    /// then the products' own compiler processes run concurrently. Outputs and
    /// the reported failure follow the same order as checking one at a time.
    pub(crate) fn check(&mut self, planned: &[PlannedProduct]) -> Result<Vec<ToolOutput>, DiagnosticBag> {
        let mut prepared = Vec::with_capacity(planned.len());
        let mut dependency_failure = None;

        for planned in planned {
            let prepare = |compiler: &mut Self| {
                let product = compiler.project_product(planned)?.clone();
                let mut outputs = Vec::new();

                let ready = compiler.check_dependencies(&product, planned.target(), &mut outputs, None, None, None)?;

                Ok::<_, DiagnosticBag>((product, outputs, ready))
            };

            match prepare(self) {
                Ok((product, outputs, ready)) => prepared.push((product, planned.target(), outputs, ready)),
                Err(diagnostics) => {
                    dependency_failure = Some(diagnostics);
                    break;
                }
            }
        }

        let compiler = &*self;

        let ready = prepared.iter().filter(|(_, _, _, ready)| *ready).collect::<Vec<_>>();

        let next = std::sync::atomic::AtomicUsize::new(0);

        // Each compiler process runs its own worker pool, so at most `worker_count`
        // processes run at once.
        let finished = std::thread::scope(|scope| {
            let workers = (0..self.worker_count.clamp(1, ready.len().max(1)))
                .map(|_| {
                    scope.spawn(|| {
                        let mut finished = Vec::new();

                        loop {
                            let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

                            let Some((product, target, _, _)) = ready.get(index) else {
                                return finished;
                            };

                            let check = compiler.run_compiler(
                                product,
                                *target,
                                CompilerAction::Check { interface: None, expected_source_digest: None },
                                None,
                            );

                            finished.push((index, check));
                        }
                    })
                })
                .collect::<Vec<_>>();

            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
                .collect::<Vec<_>>()
        });

        let mut checks = (0..ready.len()).map(|_| None).collect::<Vec<_>>();

        for (index, check) in finished {
            checks[index] = Some(check);
        }

        let mut checks = checks.into_iter().map(|check| check.expect("every ready product was checked"));
        let mut outputs = Vec::new();

        for (_, _, dependency_outputs, ready) in prepared {
            outputs.extend(dependency_outputs);

            if ready {
                outputs.push(checks.next().expect("every ready product has a check")?);
            }
        }

        match dependency_failure {
            Some(diagnostics) => Err(diagnostics),
            None => Ok(outputs),
        }
    }

    pub(crate) fn build(
        &mut self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
        progress: Option<&BuildProgressSession<'_>>,
    ) -> Result<ProductBuild, DiagnosticBag> {
        self.build_product(planned, configuration, progress, None)
    }

    pub(crate) fn build_test(
        &mut self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
        progress: Option<&BuildProgressSession<'_>>,
        evidence: &crate::tack::identity::TestProductBuildEvidence,
    ) -> Result<(ProductBuild, bray_emitter::ProductBuildIdentity), DiagnosticBag> {
        let build = self.build_product(planned, configuration, progress, Some(evidence))?;

        Ok((build, evidence.identity().clone()))
    }

    fn build_product(
        &mut self,
        planned: &PlannedProduct,
        configuration: TackBuildConfiguration,
        progress: Option<&BuildProgressSession<'_>>,
        evidence: Option<&crate::tack::identity::TestProductBuildEvidence>,
    ) -> Result<ProductBuild, DiagnosticBag> {
        let product = self.project_product(planned)?.clone();
        let mut outputs = Vec::new();

        if !self.check_dependencies(
            &product,
            planned.target(),
            &mut outputs,
            progress,
            evidence,
            Some(configuration),
        )? {
            return Ok(ProductBuild { outputs, executable: None });
        }

        let output_root = self.graph.output_root().beneath(self.workspace_root);

        let relative_output_directory =
            self.relative_output_directory(product.identity(), planned.target_name(), configuration);

        let output_directory = output_root.join(&relative_output_directory);

        std::fs::create_dir_all(&output_directory).map_err(|error| {
            operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                operation: DiagnosticProjectOperation::ProductOutputDirectory,
                path: output_directory.clone(),
                error: DiagnosticIoErrorKind::from(error.kind()),
            })
        })?;

        let test_catalog = product.kind() == ProductKind::Test;

        let output = self.run_compiler(
            &product,
            planned.target(),
            CompilerAction::Build {
                output_root,
                output_directory: relative_output_directory,
                configuration,
                test_catalog,
                build_identity: evidence.map(|evidence| evidence.identity().clone()),
                expected_source_digest: evidence.and_then(|evidence| evidence.source_inputs(product.identity())),
                inspections: self.inspections.clone(),
            },
            progress,
        )?;

        let success = output.success();

        outputs.push(output);

        let executable = if success {
            self.executable_path(&output_directory, &product, planned.target())?
        } else {
            None
        };

        Ok(ProductBuild { outputs, executable })
    }

    pub(crate) fn inspect(
        &mut self,
        planned: &PlannedProduct,
        inspection: TackInspection,
        source_id: u32,
        offset: Option<u32>,
        source: bool,
    ) -> Result<Vec<ToolOutput>, DiagnosticBag> {
        let product = self.project_product(planned)?.clone();
        let mut outputs = Vec::new();

        if !self.check_dependencies(&product, planned.target(), &mut outputs, None, None, None)? {
            return Ok(outputs);
        }

        let output = self.run_compiler(
            &product,
            planned.target(),
            CompilerAction::Inspect { inspection, source_id, offset, source },
            None,
        )?;

        outputs.push(output);

        Ok(outputs)
    }

    fn check_dependencies(
        &mut self,
        product: &ProjectProduct,
        target: BuildTarget,
        outputs: &mut Vec<ToolOutput>,
        progress: Option<&BuildProgressSession<'_>>,
        evidence: Option<&crate::tack::identity::TestProductBuildEvidence>,
        configuration: Option<TackBuildConfiguration>,
    ) -> Result<bool, DiagnosticBag> {
        let dependencies = bray_tooling::direct_product_dependencies(self.graph, product, target);

        for dependency in dependencies {
            if !self.ensure_dependency(&dependency, target, outputs, progress, evidence, configuration)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn ensure_dependency(
        &mut self,
        identity: &ProductIdentity,
        target: BuildTarget,
        outputs: &mut Vec<ToolOutput>,
        progress: Option<&BuildProgressSession<'_>>,
        evidence: Option<&crate::tack::identity::TestProductBuildEvidence>,
        configuration: Option<TackBuildConfiguration>,
    ) -> Result<bool, DiagnosticBag> {
        let key = (identity.clone(), target);

        if self.interface_matches(identity, target, evidence, configuration) {
            return Ok(true);
        }

        let source_inputs = evidence.and_then(|evidence| evidence.source_inputs(identity));

        let product = self.project_product_by_identity(identity)?.clone();

        if !product.targets().contains(&target) {
            return Err(selection_diagnostics(
                DiagnosticProjectSelectionProblem::ProductTargetUnavailable {
                    product: bray_diagnostics::DiagnosticName::of(&identity.local_name()),
                    target: bray_diagnostics::DiagnosticName::of(&target),
                },
            ));
        }

        if !self.check_dependencies(&product, target, outputs, progress, evidence, configuration)? {
            return Ok(false);
        }

        let output_root = self.graph.output_root().beneath(self.workspace_root);

        let (interface, operation, action) = if let Some(configuration) = configuration {
            let target_name = self
                .graph
                .targets()
                .iter()
                .find(|candidate| candidate.selection() == target)
                .expect("selected dependency target must belong to the workspace")
                .name();

            let relative_output_directory = self.relative_output_directory(identity, target_name, configuration);

            let output_directory = output_root.join(&relative_output_directory);

            std::fs::create_dir_all(&output_directory).map_err(|error| {
                operation_diagnostics(DiagnosticProjectCommandFailure::Io {
                    operation: DiagnosticProjectOperation::ProductOutputDirectory,
                    path: output_directory.clone(),
                    error: DiagnosticIoErrorKind::from(error.kind()),
                })
            })?;

            let interface = output_directory.join(format!("{}.brayi", identity.name()));

            let action = CompilerAction::Build {
                output_root,
                output_directory: relative_output_directory,
                configuration,
                test_catalog: product.kind() == ProductKind::Test,
                build_identity: None,
                expected_source_digest: source_inputs,
                inspections: Vec::new(),
            };

            (interface, None, action)
        } else {
            let operation =
                bray_emitter::ManagedOperation::begin(&output_root, identity, &target.identity(), &|| false)
                    .map_err(storage_diagnostics)?;

            let interface = operation.directory().join(format!("{}.brayi", identity.name()));

            let action = CompilerAction::Check {
                interface: Some(interface.clone()),
                expected_source_digest: source_inputs,
            };

            (interface, Some(operation), action)
        };

        let output = self.run_compiler(&product, target, action, progress)?;

        let success = output.success();

        outputs.push(output);

        if success {
            self.interfaces.insert(
                key,
                CheckedInterface {
                    path: interface,
                    source_input_digest: source_inputs,
                    _operation: operation,
                    configuration,
                },
            );
        }

        Ok(success)
    }

    pub(super) fn interface_matches(
        &self,
        identity: &ProductIdentity,
        target: BuildTarget,
        evidence: Option<&crate::tack::identity::TestProductBuildEvidence>,
        configuration: Option<TackBuildConfiguration>,
    ) -> bool {
        let key = (identity.clone(), target);
        let source_input_digest = evidence.and_then(|evidence| evidence.source_inputs(identity));

        self.interfaces.get(&key).is_some_and(|interface| {
            interface.source_input_digest == source_input_digest && interface.configuration == configuration
        })
    }
}

fn canonical_native_link_inputs(mut inputs: Vec<String>) -> Vec<String> {
    inputs.sort_unstable();
    inputs.dedup();

    inputs
}

#[cfg(test)]
mod tests {
    use super::canonical_native_link_inputs;

    #[test]
    fn native_link_inputs_are_canonicalized_before_use() {
        let inputs = canonical_native_link_inputs(vec![
            "B=system".to_owned(),
            "A=system".to_owned(),
            "B=system".to_owned(),
        ]);

        assert_eq!(inputs, ["A=system", "B=system"]);
    }
}
