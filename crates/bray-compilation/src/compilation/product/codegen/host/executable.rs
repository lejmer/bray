use std::collections::BTreeSet;

use bray_codegen::{CodegenLinkage, CodegenTarget};
use bray_compiler_known::RepresentationRole;
use bray_runtime_interface::{
    BinarySymbolName, ExecutableEntryResult, ExecutableHostContract, ExecutableHostContractBuilder,
    ExecutableHostEntry, RootExecution, RuntimeAbiRole, RuntimeArtifact, RuntimeCapability, RuntimeRequirements,
    RuntimeRoleBinding, RuntimeRoleImplementation, RuntimeServiceClass,
};
use bray_symbols::{GenericArgument, ProductIdentity, ProductKind};

use super::super::super::super::Compilation;
use super::super::super::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use super::super::error::NativeProductPlanningError;
use super::roles::native_host_runtime_roles;
use crate::fact::CancellationToken;

impl Compilation {
    pub(in super::super) fn product_runtime_requirements(
        &self,
        runtime: Option<&RuntimeArtifact>,
        target: &CodegenTarget,
        roles: &BTreeSet<RuntimeAbiRole>,
        mut capabilities: BTreeSet<RuntimeCapability>,
        reachability: Option<&ConcreteCodegenReachability>,
    ) -> Result<RuntimeRequirements, NativeProductPlanningError> {
        if roles
            .iter()
            .any(|role| role.service_class() == Some(RuntimeServiceClass::Execution))
        {
            capabilities.insert(RuntimeCapability::CooperativeExecution);
        }

        let requires_runtime = !roles.is_empty() || !capabilities.is_empty();

        let runtime = runtime.filter(|_| requires_runtime).map(RuntimeArtifact::contract);

        if runtime.is_none() && requires_runtime {
            return Err(NativeProductPlanningError::MissingRuntime);
        }

        let worker_cleanup = roles.contains(&RuntimeAbiRole::ThreadStaticCleanupRegistration)
            && capabilities.contains(&RuntimeCapability::CooperativeExecution);

        // The scheduler must offer every lane that a reachable task can select.
        let lanes = if capabilities.contains(&RuntimeCapability::CooperativeExecution) {
            reachable_lanes(reachability)
        } else {
            Default::default()
        };

        Ok(RuntimeRequirements::new(
            runtime.map(|runtime| runtime.identity().clone()),
            self.selected_target().target().runtime_abi(),
            runtime.map(|runtime| runtime.frame_abi()),
            target.identity().clone(),
            target.panic_abi().clone(),
            roles
                .iter()
                .copied()
                .chain(worker_cleanup.then_some(RuntimeAbiRole::ProductExecutionProvider)),
            capabilities,
            lanes,
        ))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "executable hosts combine source and native roots, static storage, runtime capabilities, target, and cancellation"
    )]
    pub(in super::super) fn executable_host(
        &self,
        product: &ProductIdentity,
        kind: ProductKind,
        roots: &[ConcreteCodegenInstance],
        reachability: Option<&ConcreteCodegenReachability>,
        statics: &[super::super::super::realization::ProductStaticHostEntry],
        native_statics: &[bray_native_artifact::NativeStatic],
        runtime: Option<&RuntimeArtifact>,
        required_capabilities: impl IntoIterator<Item = RuntimeCapability>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<Option<ExecutableHostContract>, NativeProductPlanningError> {
        if kind == ProductKind::Library {
            return Ok(None);
        }

        let mut entries = Vec::with_capacity(roots.len());

        for root_realization in roots {
            let root = reachability
                .and_then(|reachability| reachability.graph().instance(root_realization.key()))
                .expect("checked executable root must be in its reachability graph");

            let entry_result_type = root.mir().frame_descriptor().map(bray_ir::MirFrameDescriptor::result_type);

            let result = self.executable_entry_result(root_realization, entry_result_type, cancellation)?;

            let entry = match root.protected_frame_identity() {
                Some(frame) => ExecutableHostEntry::asynchronous(frame, result),
                None => ExecutableHostEntry::synchronous(result),
            };

            entries.push(entry);
        }

        if entries.is_empty() && kind != ProductKind::Test {
            panic!("checked executable product must retain its entry: kind={kind:?}");
        }

        let has_async_entries = entries
            .iter()
            .any(|entry| matches!(entry.root(), RootExecution::Asynchronous { .. }));

        let runtime_contract = runtime.map(RuntimeArtifact::contract);

        let mut runtime_roles = native_host_runtime_roles(reachability, statics, native_statics);

        if kind != ProductKind::Test {
            runtime_roles.remove(&RuntimeAbiRole::TestEntrySelection);
        }

        if has_async_entries {
            runtime_roles.extend([
                RuntimeAbiRole::RootExecution,
                RuntimeAbiRole::InactiveFrameBroadcast,
                RuntimeAbiRole::InactiveFrameResolution,
                RuntimeAbiRole::ActivationCallback,
                RuntimeAbiRole::ActivationActionReadiness,
            ]);

            runtime_roles.insert(RuntimeAbiRole::MainThreadLaneDrive);
            runtime_roles.extend(RuntimeAbiRole::host_controls());

            // The initial thread establishes main-thread execution. Only the
            // main-thread lane startup retains that identity for an async root.
            // Static cleanup is synchronous and never requires the main thread.
            runtime_roles.insert(RuntimeAbiRole::MainThreadLaneStartup);

            if runtime_roles.contains(&RuntimeAbiRole::TaskStart) {
                runtime_roles.insert(RuntimeAbiRole::ExecutionWorkersStartup);
            }

            if runtime_roles.contains(&RuntimeAbiRole::DeadlineRegistration) {
                runtime_roles.insert(RuntimeAbiRole::ExecutionDeadlinesStartup);
            }
        }

        if kind == ProductKind::Test && !entries.is_empty() {
            runtime_roles.insert(RuntimeAbiRole::TestEntrySelection);

            // A test root's capture sinks and cancellation reach its child tasks
            // through the native task callbacks of the execution this host forms.
            if has_async_entries {
                runtime_roles.insert(RuntimeAbiRole::TestExecutionConfiguration);
            }
        }

        let class = runtime_roles.iter().filter_map(|role| role.service_class()).max();

        // Only a program that uses its host attaches the entry thread and shuts the host down afterwards.
        let attached = kind == ProductKind::Test || class > Some(RuntimeServiceClass::Report);

        if !statics.is_empty() || !native_statics.is_empty() {
            runtime_roles.insert(if attached {
                RuntimeAbiRole::ProductHostControl
            } else {
                RuntimeAbiRole::UnattachedStaticControl
            });
        }

        if entries.iter().any(|entry| entry.root() == RootExecution::Synchronous) {
            let reporting = class.is_some()
                || entries
                    .iter()
                    .any(|entry| matches!(entry.result(), ExecutableEntryResult::Fallible { .. }));

            if attached {
                runtime_roles.extend([
                    RuntimeAbiRole::SynchronousRootExecution,
                    RuntimeAbiRole::StructuredShutdown,
                ]);
            } else if reporting {
                runtime_roles.extend([
                    RuntimeAbiRole::UnattachedRootExecution,
                    RuntimeAbiRole::ReportShutdown,
                ]);
            }

            if attached || reporting {
                runtime_roles.extend([
                    RuntimeAbiRole::PanicReporting,
                    RuntimeAbiRole::EntryFailureReporting,
                ]);
            }
        }

        let mut capabilities: BTreeSet<_> = required_capabilities.into_iter().collect();

        if has_async_entries {
            capabilities.insert(RuntimeCapability::MainThreadLane);
            runtime_roles.insert(RuntimeAbiRole::RuntimeInitialization);
        }

        if (kind == ProductKind::Test && !entries.is_empty())
            || runtime_roles.contains(&RuntimeAbiRole::RuntimeInitialization)
            || capabilities.contains(&RuntimeCapability::CooperativeExecution)
            || runtime_roles
                .iter()
                .any(|role| role.service_class() == Some(RuntimeServiceClass::Execution))
        {
            runtime_roles.insert(RuntimeAbiRole::ExecutionShutdown);
        }

        let requirements =
            self.product_runtime_requirements(runtime, target, &runtime_roles, capabilities, reachability)?;

        let requires_runtime = requirements.requires_implementation();
        let root_role = requirements.root_role(RootExecution::Synchronous);

        let native_entry = BinarySymbolName::try_new("main").expect("executable native entry name must be valid");

        let mut entries = entries.into_iter();

        let mut builder = match entries.next() {
            Some(first_entry) => {
                ExecutableHostContractBuilder::new(product.clone(), native_entry, first_entry, requirements)
            }
            None => ExecutableHostContractBuilder::empty(product.clone(), native_entry, requirements),
        };

        for entry in entries {
            builder.push_entry(entry);
        }

        if let Some(runtime) = runtime_contract.filter(|_| requires_runtime) {
            builder.select_runtime(runtime.clone());
        }

        for role in std::iter::once(root_role)
            .chain(RuntimeAbiRole::host_controls())
            .filter(|role| !runtime_roles.contains(role))
        {
            let symbol_name = super::super::super::realization::generated_symbol_name(
                target,
                CodegenLinkage::Internal,
                "host-role",
                &(product, role),
            )?;

            builder.push_role_binding(RuntimeRoleBinding::new(
                role,
                symbol_name,
                RuntimeRoleImplementation::CompilerLowering,
            ));
        }

        builder.finish().map(Some).map_err(|cause| match cause {
            bray_runtime_interface::ExecutableHostContractBuildError::IncompatibleRuntime(cause) => {
                NativeProductPlanningError::InvalidRuntimeSelection(
                    bray_runtime_interface::RuntimeArtifactSelectionError::IncompatibleRuntime(cause),
                )
            }
            _ => panic!("native executable-host construction failed: {cause:?}"),
        })
    }

    fn executable_entry_result(
        &self,
        root: &ConcreteCodegenInstance,
        async_result: Option<bray_symbols::TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<ExecutableEntryResult, NativeProductPlanningError> {
        let ty = match async_result {
            Some(ty) => ty,
            None => match self.codegen_instance_signature(root, cancellation)?.result() {
                bray_codegen::CodegenResultMapping::Void => {
                    return Ok(ExecutableEntryResult::Unit);
                }
                bray_codegen::CodegenResultMapping::Direct { ty, .. } => *ty,
                bray_codegen::CodegenResultMapping::Indirect { pointee, .. } => *pointee,
            },
        };

        let values = self.semantic_value_store()?;

        let data = values.type_data(ty);

        let bray_symbols::TypeData::Named { definition, .. } = data else {
            panic!("checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}");
        };

        let role = super::super::super::super::foreign::compiler_known_representation(self, *definition);

        match role {
            Some(RepresentationRole::Unit) => Ok(ExecutableEntryResult::Unit),
            Some(RepresentationRole::ScalarI32) => Ok(ExecutableEntryResult::I32),
            Some(RepresentationRole::Result) => {
                let representation = self
                    .available_compiler_known_symbols()
                    .result_representation()
                    .expect("selected compiler-known Result must have its representation");

                let bray_symbols::TypeData::Named { substitution, .. } = data else {
                    panic!(
                        "checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}"
                    );
                };

                let substitution = values.generic_substitution_data(*substitution);

                let [success, error] = substitution.bindings() else {
                    panic!(
                        "checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}"
                    );
                };

                let GenericArgument::Type(success) = success.argument() else {
                    panic!(
                        "checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}"
                    );
                };

                let success = values.type_data(success);

                let bray_symbols::TypeData::Named { definition, .. } = success else {
                    panic!(
                        "checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}"
                    );
                };

                if super::super::super::super::foreign::compiler_known_representation(self, *definition)
                    != Some(RepresentationRole::Unit)
                {
                    panic!(
                        "checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}"
                    );
                }

                let GenericArgument::Type(error) = error.argument() else {
                    panic!(
                        "checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}"
                    );
                };

                Ok(ExecutableEntryResult::Fallible {
                    ty,
                    error,
                    success_variant: representation.success_variant(),
                })
            }
            _ => panic!(
                "checked executable entry result requires its established runtime representation: type={ty:?}, role={role:?}"
            ),
        }
    }
}

/// Lanes required by reachable frame operations and generated lifecycle helpers.
fn reachable_lanes(
    reachability: Option<&ConcreteCodegenReachability>,
) -> BTreeSet<bray_runtime_interface::ExecutionLaneRequirement> {
    reachability
        .into_iter()
        .flat_map(|reachability| {
            reachability
                .graph()
                .instances()
                .iter()
                .flat_map(|instance| reachability.instance_lanes(instance))
        })
        .collect()
}
