use std::collections::{BTreeMap, BTreeSet};

use bray_codegen::{
    CodegenLinkage, CodegenMappings, CodegenProductHostMapping, CodegenProductHostStatic,
    CodegenTarget,
};
use bray_compiler_known::RepresentationRole;
use bray_runtime_interface::{
    BinarySymbolName, ExecutableEntryResult, ExecutableHostContract, ExecutableHostContractBuilder,
    ExecutableHostEntry, RootExecution, RuntimeAbiRole, RuntimeArtifact, RuntimeCapability,
    RuntimeRequirements, RuntimeRoleBinding, RuntimeRoleImplementation, RuntimeServiceClass,
};
use bray_symbols::{GenericArgument, ProductIdentity, ProductKind};

use super::super::super::Compilation;
use super::super::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use super::NativeDemand;
use super::error::NativeProductPlanningError;
use crate::fact::CancellationToken;

impl Compilation {
    #[expect(
        clippy::too_many_arguments,
        reason = "product residency combines source and native storage with the selected host role implementations"
    )]
    pub(super) fn codegen_product_host_mapping(
        &self,
        product: &ProductIdentity,
        mappings: &[CodegenMappings],
        entries: &[super::super::realization::ProductStaticHostEntry],
        native_statics: &[bray_native_artifact::NativeStatic],
        execution: Option<bray_symbols::CallableExecution>,
        executable_host: Option<&ExecutableHostContract>,
        mut runtime_dependencies: BTreeMap<
            bray_runtime_abi::NativeStaticIdentity,
            Vec<bray_runtime_abi::NativeStaticIdentity>,
        >,
        target: &CodegenTarget,
    ) -> Result<Option<CodegenProductHostMapping>, NativeProductPlanningError> {
        let foreign_entry = mappings
            .iter()
            .flat_map(CodegenMappings::symbols)
            .any(|symbol| {
                symbol.native_entry().is_some_and(|entry| {
                    entry.kind() == bray_runtime_interface::NativeEntryKind::ForeignCallback
                })
            });

        let publishes_value = mappings
            .iter()
            .flat_map(CodegenMappings::symbols)
            .any(|symbol| {
                let bray_codegen::CodegenSymbolKey::Runtime(runtime) = symbol.key() else {
                    return false;
                };

                requires_native_product_host(runtime.role())
                    && !executable_host
                        .and_then(|host| host.role_binding(runtime.role()))
                        .is_some_and(|binding| {
                            binding.implementation() == RuntimeRoleImplementation::CompilerLowering
                        })
            });

        if entries.is_empty() && native_statics.is_empty() && !foreign_entry && !publishes_value {
            return Ok(None);
        }

        let owner = mappings
            .iter()
            .find(|mapping| {
                mapping
                    .static_storages()
                    .iter()
                    .any(bray_codegen::CodegenStaticStorageMapping::defines_storage)
            })
            .or_else(|| mappings.first())
            .map(CodegenMappings::unit)
            .expect("product host entries require an emitted host or static unit");

        let mut realizations = BTreeMap::new();

        for mapping in mappings.iter().flat_map(CodegenMappings::static_storages) {
            if let Some(previous) = realizations.insert(mapping.instance(), mapping)
                && previous.symbol() != mapping.symbol()
            {
                panic!(
                    "static {:?} must have one emitted symbol, found {:?} and {:?}",
                    mapping.instance(),
                    previous.symbol(),
                    mapping.symbol()
                );
            }
        }

        let descriptor_symbol = BinarySymbolName::try_new(bray_codegen::LINKED_PRODUCT_HOST_SYMBOL)
            .expect("linked product descriptor symbol must be valid");

        let control_symbol = super::super::realization::generated_symbol_name(
            target,
            CodegenLinkage::LinkOnce,
            "product_host_control",
            product,
        )?;

        let identity = bray_runtime_abi::NativeProductIdentity::new(
            super::super::realization::generated_identity("product_host", product),
        );

        let mut statics = entries
            .iter()
            .enumerate()
            .map(|(order, entry)| {
                let mapping = realizations
                    .get(entry.key())
                    .expect("retained source static must have its emitted storage mapping");

                let host_symbol = BinarySymbolName::try_new(mapping.host_name())
                    .expect("emitted static host symbol must be a valid binary name");

                let identity = bray_runtime_abi::NativeStaticIdentity::new(
                    super::super::realization::generated_identity("static_host", entry.key()),
                );

                let dependencies = entry
                    .dependencies()
                    .iter()
                    .map(|dependency| static_dependency_identity(dependency, native_statics));

                let order = u64::try_from(order)
                    .expect("retained static ordinal must fit the native host ABI");

                CodegenProductHostStatic::new(
                    host_symbol,
                    identity,
                    entry.key().duration(),
                    order,
                    dependencies,
                )
            })
            .collect::<Vec<_>>();

        statics.extend(native_statics.iter().map(|entry| {
            CodegenProductHostStatic::new(
                BinarySymbolName::try_new(entry.symbol())
                    .expect("validated native static symbol must be valid"),
                bray_runtime_abi::NativeStaticIdentity::new(entry.identity()),
                entry.duration(),
                0,
                entry
                    .dependencies()
                    .iter()
                    .copied()
                    .map(bray_runtime_abi::NativeStaticIdentity::new),
            )
        }));

        let key_inputs = entries
            .iter()
            .map(|entry| {
                (
                    bray_runtime_abi::NativeStaticIdentity::new(
                        super::super::realization::generated_identity("static_host", entry.key()),
                    ),
                    entry.order_key(),
                )
            })
            .chain(native_statics.iter().map(|entry| {
                (
                    bray_runtime_abi::NativeStaticIdentity::new(entry.identity()),
                    entry.order_key(),
                )
            }));

        let mut order_keys = BTreeMap::new();

        for (identity, key) in key_inputs {
            if let Some(previous) = order_keys.insert(identity, key)
                && previous != key
            {
                return Err(NativeProductPlanningError::NativeResolution(
                    bray_native_artifact::NativeResolutionError::ConflictingStatic(
                        identity.bytes(),
                    ),
                ));
            }
        }

        for entry in entries {
            let identity = bray_runtime_abi::NativeStaticIdentity::new(
                super::super::realization::generated_identity("static_host", entry.key()),
            );

            runtime_dependencies.entry(identity).or_default().extend(
                entry
                    .runtime_dependencies()
                    .iter()
                    .map(|provider| static_dependency_identity(provider, native_statics)),
            );
        }

        let statics = order_product_statics(statics, &order_keys, &runtime_dependencies)
            .map_err(NativeProductPlanningError::NativeResolution)?;

        // The product mapping owns the Arc-backed unit identity after preparation returns.
        Ok(Some(
            CodegenProductHostMapping::try_new(
                owner.clone(),
                identity,
                descriptor_symbol,
                control_symbol,
                statics,
            )
            .expect("ordered static host contributions must form a valid product mapping")
            .with_execution(product_execution(entries, native_statics).or(execution)),
        ))
    }

    pub(super) fn product_runtime_requirements(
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

        let runtime = runtime
            .filter(|_| requires_runtime)
            .map(RuntimeArtifact::contract);

        if runtime.is_none() && requires_runtime {
            return Err(NativeProductPlanningError::MissingRuntime);
        }

        let worker_cleanup = roles.contains(&RuntimeAbiRole::ThreadStaticCleanupRegistration)
            && capabilities.contains(&RuntimeCapability::CooperativeExecution);

        // The scheduler must offer every lane that a reachable task can select.
        let lanes = capabilities
            .contains(&RuntimeCapability::CooperativeExecution)
            .then(|| reachable_lanes(reachability))
            .unwrap_or_default();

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
    pub(super) fn executable_host(
        &self,
        product: &ProductIdentity,
        kind: ProductKind,
        roots: &[ConcreteCodegenInstance],
        reachability: Option<&ConcreteCodegenReachability>,
        statics: &[super::super::realization::ProductStaticHostEntry],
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

            let entry_result_type = root
                .mir()
                .frame_descriptor()
                .map(bray_ir::MirFrameDescriptor::result_type);

            let result =
                self.executable_entry_result(root_realization, entry_result_type, cancellation)?;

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
        }

        let cleanup = cleanup_capabilities(statics, native_statics);

        // The initial thread establishes main-thread execution. Only the
        // main-thread lane startup retains that identity for an async root or
        // for product cleanup that requires it after a synchronous root.
        let main_thread_lane =
            has_async_entries || cleanup.contains(&RuntimeCapability::MainThreadLane);

        if main_thread_lane {
            runtime_roles.insert(RuntimeAbiRole::MainThreadLaneStartup);

            // Asynchronous product cleanup starts its finalizers in this
            // execution, so it needs the worker service like a reachable start.
            if runtime_roles.contains(&RuntimeAbiRole::TaskStart)
                || cleanup.contains(&RuntimeCapability::CooperativeExecution)
            {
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
            if main_thread_lane {
                runtime_roles.insert(RuntimeAbiRole::TestExecutionConfiguration);
            }
        }

        let synchronous_host_runtime = entries
            .iter()
            .any(|entry| entry.root() == RootExecution::Synchronous)
            && (kind == ProductKind::Test
                || runtime_roles
                    .iter()
                    .any(|role| role.service_class() == Some(RuntimeServiceClass::Host))
                || entries
                    .iter()
                    .any(|entry| matches!(entry.result(), ExecutableEntryResult::Fallible { .. })));

        if synchronous_host_runtime {
            runtime_roles.extend([
                RuntimeAbiRole::SynchronousRootExecution,
                RuntimeAbiRole::PanicReporting,
                RuntimeAbiRole::EntryFailureReporting,
                RuntimeAbiRole::StructuredShutdown,
            ]);
        }

        let mut capabilities: BTreeSet<_> =
            required_capabilities.into_iter().chain(cleanup).collect();

        if main_thread_lane {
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
            runtime_roles.insert(RuntimeAbiRole::CleanupIncidentReporting);
        }

        let requirements =
            self.product_runtime_requirements(
                runtime,
                target,
                &runtime_roles,
                capabilities,
                reachability,
            )?;

        let requires_runtime = requirements.requires_implementation();

        let native_entry =
            BinarySymbolName::try_new("main").expect("executable native entry name must be valid");

        let mut entries = entries.into_iter();

        let mut builder = match entries.next() {
            Some(first_entry) => ExecutableHostContractBuilder::new(
                product.clone(),
                native_entry,
                first_entry,
                requirements,
            ),
            None => {
                ExecutableHostContractBuilder::empty(product.clone(), native_entry, requirements)
            }
        };

        for entry in entries {
            builder.push_entry(entry);
        }

        if let Some(runtime) = runtime_contract.filter(|_| requires_runtime) {
            builder.select_runtime(runtime.clone());
        }

        let root_role = if runtime_roles.contains(&RuntimeAbiRole::SynchronousRootExecution) {
            RuntimeAbiRole::SynchronousRootExecution
        } else {
            RuntimeAbiRole::RootExecution
        };

        for role in std::iter::once(root_role)
            .chain(RuntimeAbiRole::host_controls())
            .filter(|role| !runtime_roles.contains(role))
        {
            let symbol_name = super::super::realization::generated_symbol_name(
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
            bray_runtime_interface::ExecutableHostContractBuildError::IncompatibleRuntime(
                cause,
            ) => NativeProductPlanningError::InvalidRuntimeSelection(
                bray_runtime_interface::RuntimeArtifactSelectionError::IncompatibleRuntime(cause),
            ),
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
            None => match self
                .codegen_instance_signature(root, cancellation)?
                .result()
            {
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
            panic!(
                "checked executable entry result has an incompatible representation: type={ty:?}, data={data:?}"
            );
        };

        let role = super::super::super::foreign::compiler_known_representation(self, *definition);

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

                if super::super::super::foreign::compiler_known_representation(self, *definition)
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

pub(super) fn publishes_native_report(role: RuntimeAbiRole) -> bool {
    role.contract()
        .effects()
        .contains(&bray_runtime_interface::RuntimeRoleContractEffect::ConstructPanicReport)
        || role.native_signature().is_some_and(|signature| {
            matches!(
                signature.result(),
                bray_runtime_interface::RuntimeAbiType::PanicReport
                    | bray_runtime_interface::RuntimeAbiType::RunOutcome
                    | bray_runtime_interface::RuntimeAbiType::FrameProgress
            )
        })
}

fn requires_native_product_host(role: RuntimeAbiRole) -> bool {
    publishes_native_report(role)
        || role.contract().effects().iter().any(|effect| {
            matches!(
                effect,
                bray_runtime_interface::RuntimeRoleContractEffect::ReportPanic
                    | bray_runtime_interface::RuntimeRoleContractEffect::ReportEntryFailure
            )
        })
}

pub(super) fn native_static_host_entries(
    kind: ProductKind,
    native_statics: &[bray_native_artifact::NativeStatic],
    source_statics: &[super::super::realization::ProductStaticHostEntry],
    runtime_dependencies: &BTreeMap<
        bray_runtime_abi::NativeStaticIdentity,
        Vec<bray_runtime_abi::NativeStaticIdentity>,
    >,
) -> Vec<bray_native_artifact::NativeStatic> {
    let contributions = native_statics
        .iter()
        .map(|entry| (entry.identity(), entry))
        .collect::<BTreeMap<_, _>>();

    let retained = bray_base::transitive_dependencies(
        native_statics
            .iter()
            .filter(|entry| kind == ProductKind::Library || entry.requires_host())
            .map(bray_native_artifact::NativeStatic::identity)
            .chain(
                source_statics
                    .iter()
                    .flat_map(|entry| {
                        entry
                            .dependencies()
                            .iter()
                            .chain(entry.runtime_dependencies())
                    })
                    .map(|key| static_dependency_identity(key, native_statics).bytes()),
            ),
        |identity| {
            contributions
                .get(identity)
                .into_iter()
                .flat_map(|entry| entry.dependencies())
                .copied()
                .chain(
                    runtime_dependencies
                        .get(&bray_runtime_abi::NativeStaticIdentity::new(*identity))
                        .into_iter()
                        .flatten()
                        .map(|identity| identity.bytes()),
                )
        },
    );

    native_statics
        .iter()
        .filter(|entry| retained.contains(&entry.identity()))
        .cloned()
        .collect()
}

fn static_dependency_identity(
    key: &bray_codegen::CodegenStaticInstanceKey,
    native_statics: &[bray_native_artifact::NativeStatic],
) -> bray_runtime_abi::NativeStaticIdentity {
    let identity = native_statics
        .iter()
        .find(|entry| entry.order_key() == key.order_key() && entry.duration() == key.duration())
        .map_or_else(
            || super::super::realization::generated_identity("static_host", key),
            bray_native_artifact::NativeStatic::identity,
        );

    bray_runtime_abi::NativeStaticIdentity::new(identity)
}

pub(super) fn native_runtime_static_dependencies(
    selected: &bray_native_artifact::NativeUnitSelection,
    runtime: Option<&bray_runtime_interface::RuntimeArtifactPlan>,
    target: &CodegenTarget,
) -> BTreeMap<bray_runtime_abi::NativeStaticIdentity, Vec<bray_runtime_abi::NativeStaticIdentity>> {
    let providers = runtime
        .into_iter()
        .flat_map(|runtime| runtime.native_index().units())
        .flat_map(bray_native_artifact::NativeUnit::statics)
        .map(bray_native_artifact::NativeStatic::identity)
        .collect::<BTreeSet<_>>();

    let target = bray_target::NativeTarget::for_identity(target.identity())
        .expect("native static hosting requires a native target");

    selected
        .statics()
        .iter()
        // A trivial static has no lifecycle that can call these providers. Native
        // unit references may also belong to functions co-emitted with its data.
        .filter(|entry| entry.requires_host())
        .filter_map(|entry| {
            let symbol = super::link::required_native_symbol(&target, entry.symbol());

            let accesses = selected
                .static_accesses(&symbol)
                .expect("retained native static must publish its access summary");

            let dependencies = accesses
                .iter()
                .copied()
                .filter(|provider| *provider != entry.identity() && providers.contains(provider))
                .map(bray_runtime_abi::NativeStaticIdentity::new)
                .collect::<Vec<_>>();

            (!dependencies.is_empty()).then(|| {
                (
                    bray_runtime_abi::NativeStaticIdentity::new(entry.identity()),
                    dependencies,
                )
            })
        })
        .collect()
}

/// Lanes required by reachable frame operations and generated lifecycle helpers.
fn reachable_lanes(
    reachability: Option<&ConcreteCodegenReachability>,
) -> BTreeSet<bray_runtime_interface::ExecutionLaneRequirement> {
    reachability
        .into_iter()
        .flat_map(|reachability| {
            reachability.graph().instances().iter().flat_map(move |instance| {
                let frames = instance
                    .mir()
                    .frame_descriptor()
                    .into_iter()
                    .flat_map(|frame| frame.states())
                    .flat_map(|state| state.retention().operation_requirements().iter().copied());

                frames
                    .chain(reachability.execution_requirements(instance.key()))
                    .flatten()
                    .copied()
            })
        })
        .collect()
}

pub(super) fn native_host_runtime_roles(
    reachability: Option<&ConcreteCodegenReachability>,
    statics: &[super::super::realization::ProductStaticHostEntry],
    native_statics: &[bray_native_artifact::NativeStatic],
) -> BTreeSet<RuntimeAbiRole> {
    let mut roles = reachability
        .into_iter()
        .flat_map(ConcreteCodegenReachability::demands)
        .filter_map(NativeDemand::role)
        .collect::<BTreeSet<_>>();

    if !statics.is_empty() || !native_statics.is_empty() {
        roles.extend([
            RuntimeAbiRole::ProductHostControl,
            RuntimeAbiRole::CleanupShieldEnter,
            RuntimeAbiRole::CleanupShieldLeave,
        ]);
    }

    // The executable driver already owns services through result and
    // synchronous static cleanup. A separate product execution binding is
    // needed for suspending cleanup or worker attachment cleanup only.
    if product_execution(statics, native_statics).is_some() {
        roles.insert(RuntimeAbiRole::ProductExecutionProvider);
    }

    if statics
        .iter()
        .any(super::super::realization::ProductStaticHostEntry::has_cleanup_storage)
    {
        roles.extend([
            RuntimeAbiRole::OutgoingAdmission,
            RuntimeAbiRole::OutgoingDischarge,
        ]);
    }

    if statics
        .iter()
        .any(super::super::realization::ProductStaticHostEntry::has_cleanup_incident)
    {
        roles.extend([
            RuntimeAbiRole::CleanupStorageRelease,
            RuntimeAbiRole::CleanupStorageClaim,
            RuntimeAbiRole::ProviderReferenceRelease,
        ]);
    }

    let exact_thread = |duration| duration == bray_symbols::StaticStorageDuration::ExactThread;

    if statics.iter().any(|entry| exact_thread(entry.key().duration()))
        || native_statics.iter().any(|entry| exact_thread(entry.duration()))
    {
        roles.insert(RuntimeAbiRole::ThreadAttachmentIdentity);
    }

    // Only exact-thread storage with cleanup enrolls with its attachment.
    if statics
        .iter()
        .any(|entry| exact_thread(entry.key().duration()) && entry.cleanup_execution().is_some())
        || native_statics
            .iter()
            .any(|entry| exact_thread(entry.duration()) && entry.cleanup_execution().is_some())
    {
        roles.insert(RuntimeAbiRole::ThreadStaticCleanupRegistration);
    }

    roles
}

pub(super) fn retain_report_host_control(roles: &mut BTreeSet<RuntimeAbiRole>) {
    if roles.iter().copied().any(requires_native_product_host) {
        roles.insert(RuntimeAbiRole::ProductHostControl);
    }
}

pub(super) fn product_execution(
    statics: &[super::super::realization::ProductStaticHostEntry],
    native_statics: &[bray_native_artifact::NativeStatic],
) -> Option<bray_symbols::CallableExecution> {
    use bray_symbols::CallableExecution;

    let executions = statics
        .iter()
        .filter_map(|entry| entry.cleanup_execution())
        .chain(
            native_statics
                .iter()
                .filter_map(|entry| entry.cleanup_execution()),
        );

    executions
        .filter(|execution| *execution == CallableExecution::Asynchronous)
        .max()
}

/// Execution capabilities that product static cleanup selects.
pub(super) fn cleanup_capabilities(
    statics: &[super::super::realization::ProductStaticHostEntry],
    native_statics: &[bray_native_artifact::NativeStatic],
) -> BTreeSet<RuntimeCapability> {
    let mut capabilities = BTreeSet::new();

    if product_execution(statics, native_statics)
        == Some(bray_symbols::CallableExecution::Asynchronous)
    {
        capabilities.insert(RuntimeCapability::CooperativeExecution);
    }

    if statics
        .iter()
        .any(super::super::realization::ProductStaticHostEntry::requires_main_thread_cleanup)
        || native_statics
            .iter()
            .any(bray_native_artifact::NativeStatic::requires_main_thread)
    {
        capabilities.insert(RuntimeCapability::MainThreadLane);
    }

    // A dependency's native finalizer frame is not reachable from this
    // product, so its lane requirements are unknown. Offer every lane to it.
    if native_statics.iter().any(|entry| {
        entry.cleanup_execution() == Some(bray_symbols::CallableExecution::Asynchronous)
    }) {
        capabilities.extend([
            RuntimeCapability::BlockingLanes,
            RuntimeCapability::ComputeLanes,
        ]);
    }

    capabilities
}

fn order_product_statics(
    entries: Vec<CodegenProductHostStatic>,
    order_keys: &BTreeMap<bray_runtime_abi::NativeStaticIdentity, &[u8]>,
    runtime_dependencies: &BTreeMap<
        bray_runtime_abi::NativeStaticIdentity,
        Vec<bray_runtime_abi::NativeStaticIdentity>,
    >,
) -> Result<Vec<CodegenProductHostStatic>, bray_native_artifact::NativeResolutionError> {
    use bray_native_artifact::NativeResolutionError as Error;

    let mut unique = BTreeMap::<_, CodegenProductHostStatic>::new();
    let mut order_identities = BTreeMap::new();

    for entry in entries {
        if let Some(previous) = unique.get(&entry.identity())
            && (previous.host_symbol() != entry.host_symbol()
                || previous.duration() != entry.duration()
                || previous.dependencies() != entry.dependencies())
        {
            return Err(Error::ConflictingStatic(entry.identity().bytes()));
        }

        if let Some(previous) =
            order_identities.insert(order_keys[&entry.identity()], entry.identity())
            && previous != entry.identity()
        {
            return Err(Error::AmbiguousStaticOrder {
                first: previous.bytes(),
                second: entry.identity().bytes(),
            });
        }

        unique.insert(entry.identity(), entry);
    }

    for entry in unique.values() {
        for provider in entry.dependencies().iter().chain(
            runtime_dependencies
                .get(&entry.identity())
                .into_iter()
                .flatten(),
        ) {
            assert!(
                unique.contains_key(provider),
                "resolved static lifecycle provider {provider:?} must have a product host entry"
            );
        }
    }

    let dependencies = unique
        .iter()
        .map(|(identity, entry)| {
            (
                *identity,
                entry
                    .dependencies()
                    .iter()
                    .copied()
                    .chain(
                        runtime_dependencies
                            .get(identity)
                            .into_iter()
                            .flatten()
                            .copied(),
                    )
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>(),
            )
        })
        .collect();

    let ordered = super::super::structural_order::dependency_order(&dependencies, order_keys)
        .map_err(|cycle| {
            Error::StaticLifecycleCycle(
                cycle.into_iter().map(|identity| identity.bytes()).collect(),
            )
        })?;

    Ok(ordered
        .into_iter()
        .enumerate()
        .map(|(order, identity)| {
            let entry = unique
                .remove(&identity)
                .expect("ordered static must have an entry");

            CodegenProductHostStatic::new(
                entry.host_symbol().clone(),
                entry.identity(),
                entry.duration(),
                u64::try_from(order).expect("static count must fit u64"),
                entry.dependencies().iter().copied(),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::order_product_statics;
    use bray_codegen::CodegenProductHostStatic;
    use bray_native_artifact::NativeResolutionError;
    use bray_runtime_abi::NativeStaticIdentity;
    use bray_runtime_interface::BinarySymbolName;
    use bray_symbols::StaticStorageDuration;
    use std::collections::BTreeMap;

    fn entry(id: u8, dependencies: &[u8]) -> CodegenProductHostStatic {
        CodegenProductHostStatic::new(
            BinarySymbolName::try_new(format!("static_{id}"))
                .expect("fixture binary symbol name must be valid"),
            NativeStaticIdentity::new([id; 32]),
            StaticStorageDuration::Product,
            0,
            dependencies
                .iter()
                .map(|id| NativeStaticIdentity::new([*id; 32])),
        )
    }

    #[test]
    fn native_hosts_keep_lifecycle_providers_without_hosting_unrelated_plain_storage() {
        let entry = |identity: u8, requires_host: bool, dependencies: Vec<[u8; 32]>| {
            bray_native_artifact::NativeStatic::new(
                bray_base::NonEmptySharedStr::try_new(format!("host_{identity}"))
                    .expect("fixture non empty shared str must be valid"),
                [identity; 32],
                vec![identity].into(),
                StaticStorageDuration::Product,
                dependencies,
                requires_host.then_some(bray_symbols::CallableExecution::Synchronous),
                false,
            )
        };

        let statics = [
            entry(1, true, vec![[2; 32]]),
            entry(2, false, vec![]),
            entry(3, false, vec![]),
        ];

        assert_eq!(
            super::native_static_host_entries(
                bray_symbols::ProductKind::Executable,
                &statics,
                &[],
                &BTreeMap::new()
            ),
            statics[..2]
        );

        assert_eq!(
            super::native_static_host_entries(
                bray_symbols::ProductKind::Test,
                &statics,
                &[],
                &BTreeMap::new()
            ),
            statics[..2]
        );

        assert_eq!(
            super::native_static_host_entries(
                bray_symbols::ProductKind::Library,
                &statics,
                &[],
                &BTreeMap::new()
            ),
            statics
        );

        assert!(
            super::native_static_host_entries(
                bray_symbols::ProductKind::Executable,
                &statics[1..],
                &[],
                &BTreeMap::new(),
            )
            .is_empty()
        );
    }

    #[test]
    fn imported_cleanup_retains_and_orders_runtime_providers_without_changing_portable_records() {
        let consumer = bray_native_artifact::NativeStatic::new(
            bray_base::NonEmptySharedStr::try_new("consumer")
                .expect("fixture non empty shared str must be valid"),
            [2; 32],
            vec![2].into(),
            StaticStorageDuration::Product,
            [],
            Some(bray_symbols::CallableExecution::Synchronous),
            false,
        );

        let provider = bray_native_artifact::NativeStatic::new(
            bray_base::NonEmptySharedStr::try_new("provider")
                .expect("fixture non empty shared str must be valid"),
            [1; 32],
            vec![1].into(),
            StaticStorageDuration::Product,
            [],
            None,
            false,
        );

        let first = NativeStaticIdentity::new([1; 32]);
        let second = NativeStaticIdentity::new([2; 32]);
        let dependencies = BTreeMap::from([(second, vec![first])]);
        let statics = [provider, consumer];

        let retained = super::native_static_host_entries(
            bray_symbols::ProductKind::Executable,
            &statics,
            &[],
            &dependencies,
        );

        assert_eq!(retained, statics);

        let keys = BTreeMap::from([(first, b"a".as_slice()), (second, b"b".as_slice())]);

        let ordered =
            order_product_statics(vec![entry(1, &[]), entry(2, &[])], &keys, &dependencies)
                .expect("fixture `order_product_statics` call must succeed");

        assert_eq!(
            ordered
                .iter()
                .map(CodegenProductHostStatic::identity)
                .collect::<Vec<_>>(),
            [second, first]
        );

        assert!(ordered.iter().all(|entry| entry.dependencies().is_empty()));
    }

    #[test]
    fn imported_asynchronous_cleanup_selects_its_main_thread_lane_and_every_lane() {
        use bray_runtime_interface::RuntimeCapability;
        use bray_symbols::CallableExecution;

        let entry = |identity: u8, execution: CallableExecution, main_thread: bool| {
            bray_native_artifact::NativeStatic::new(
                bray_base::NonEmptySharedStr::try_new(format!("host_{identity}"))
                    .expect("fixture non empty shared str must be valid"),
                [identity; 32],
                vec![identity].into(),
                StaticStorageDuration::Product,
                [],
                Some(execution),
                main_thread,
            )
        };

        let synchronous = entry(1, CallableExecution::Synchronous, false);

        assert!(super::cleanup_capabilities(&[], std::slice::from_ref(&synchronous)).is_empty());

        assert_eq!(
            super::cleanup_capabilities(
                &[],
                &[synchronous, entry(2, CallableExecution::Asynchronous, true)]
            ),
            std::collections::BTreeSet::from([
                RuntimeCapability::CooperativeExecution,
                RuntimeCapability::BlockingLanes,
                RuntimeCapability::ComputeLanes,
                RuntimeCapability::MainThreadLane,
            ])
        );
    }

    #[test]
    #[should_panic(expected = "must have a product host entry")]
    fn product_host_requires_the_resolved_static_closure() {
        let first = NativeStaticIdentity::new([1; 32]);
        let keys = BTreeMap::from([(first, b"a".as_slice())]);
        let _ = order_product_statics(vec![entry(1, &[2])], &keys, &BTreeMap::new());
    }

    #[test]
    fn imported_lifecycle_dependencies_are_validated_before_ordering() {
        let first = NativeStaticIdentity::new([1; 32]);
        let second = NativeStaticIdentity::new([2; 32]);
        let keys = BTreeMap::from([(first, b"a".as_slice()), (second, b"b".as_slice())]);

        assert!(matches!(
            order_product_statics(
                vec![entry(1, &[2]), entry(2, &[1])],
                &keys,
                &BTreeMap::new()
            ),
            Err(NativeResolutionError::StaticLifecycleCycle(_))
        ));

        assert!(matches!(
            order_product_statics(
                vec![entry(1, &[]), entry(1, &[2]), entry(2, &[])],
                &keys,
                &BTreeMap::new()
            ),
            Err(NativeResolutionError::ConflictingStatic(_))
        ));

        let same_key = BTreeMap::from([(first, b"a".as_slice()), (second, b"a".as_slice())]);

        assert!(matches!(
            order_product_statics(
                vec![entry(1, &[]), entry(2, &[])],
                &same_key,
                &BTreeMap::new()
            ),
            Err(NativeResolutionError::AmbiguousStaticOrder { .. })
        ));

        let ordered = order_product_statics(
            vec![entry(1, &[]), entry(1, &[]), entry(2, &[1])],
            &keys,
            &BTreeMap::new(),
        )
        .expect("fixture `order_product_statics` call must succeed");

        assert_eq!(
            ordered
                .iter()
                .map(CodegenProductHostStatic::identity)
                .collect::<Vec<_>>(),
            [second, first]
        );
    }
}
