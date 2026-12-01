use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_codegen::{
    CodegenInstanceKey, CodegenMappings, CodegenOptions, CodegenPartitionPolicy, CodegenTarget,
    CodegenUnit, DebugInformationMode, partition_codegen_units,
};
use bray_runtime_interface::{
    ExecutableHostContract, RuntimeArtifact, RuntimeArtifactPlan, RuntimeCapability,
};
use bray_symbols::{ProductIdentity, ProductKind};

use super::super::super::Compilation;
use super::super::realization::ProductStaticHostEntry;
use super::super::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use super::error::{NativeProductPlanningError, native_batch_error};
use super::host::{native_host_runtime_roles, product_execution, requires_main_thread_cleanup};
use super::implementation::{GENERATED_HOST_UNIT, bound_template};
use super::{ConcreteCodegenRoot, NativeDemand, NativeDemandReason};
use crate::fact::{BatchWork, CancellationToken};

type ExecutableHostClosure = (
    Option<ExecutableHostContract>,
    Option<RuntimeArtifactPlan>,
    Vec<super::super::realization::ProductStaticHostEntry>,
    Vec<bray_native_artifact::NativeStatic>,
    super::super::realization::NativeCallableEffects,
    BTreeMap<bray_runtime_abi::NativeStaticIdentity, Vec<bray_runtime_abi::NativeStaticIdentity>>,
    Option<bray_symbols::CallableExecution>,
);

pub(super) struct NativeCodegenPreparation {
    pub(super) native_links: Vec<(
        bray_symbols::NativeLinkRequirement,
        bray_linker::LinkInputProvenance,
    )>,
    pub(super) host: Option<ExecutableHostContract>,
    pub(super) runtime: Option<RuntimeArtifactPlan>,
    pub(super) units: Arc<[CodegenUnit]>,
    pub(super) mappings: Vec<CodegenMappings>,
    pub(super) host_statics: Vec<ProductStaticHostEntry>,
    pub(super) native_statics: Vec<bray_native_artifact::NativeStatic>,
    pub(super) native_main_thread: BTreeSet<CodegenInstanceKey>,
    pub(super) runtime_dependencies: BTreeMap<
        bray_runtime_abi::NativeStaticIdentity,
        Vec<bray_runtime_abi::NativeStaticIdentity>,
    >,
    pub(super) execution: Option<bray_symbols::CallableExecution>,
}

impl Compilation {
    #[expect(
        clippy::too_many_arguments,
        reason = "host closure combines existing semantic and native phase contracts"
    )]
    pub(super) fn close_executable_host(
        &self,
        product: &ProductIdentity,
        kind: ProductKind,
        final_image: bool,
        entry_roots: &[ConcreteCodegenInstance],
        source_reachability: &mut Option<ConcreteCodegenReachability>,
        runtime: Option<&RuntimeArtifact>,
        required_capabilities: impl IntoIterator<Item = RuntimeCapability>,
        target: &CodegenTarget,
        options: bray_codegen::CodegenOptions,
        allow_bitcode: bool,
        cancellation: &CancellationToken,
    ) -> Result<ExecutableHostClosure, NativeProductPlanningError> {
        let required_capabilities = required_capabilities.into_iter().collect::<Vec<_>>();
        let mut host_statics = Vec::new();
        let mut native_statics = Vec::new();

        loop {
            let host = self.profile_native_product_operation(
                crate::profile::ProfileOperation::NativeHostPreparation,
                || {
                    self.executable_host(
                        product,
                        kind,
                        entry_roots,
                        source_reachability.as_ref(),
                        &host_statics,
                        &native_statics,
                        runtime,
                        required_capabilities.iter().copied(),
                        target,
                        cancellation,
                    )
                },
            )?;

            let library_requirements;

            let requirements = match host.as_ref() {
                Some(host) => Some(host.requirements()),
                None if final_image => {
                    let mut roles = native_host_runtime_roles(
                        source_reachability.as_ref(),
                        &host_statics,
                        &native_statics,
                    );

                    super::host::retain_report_host_control(&mut roles);

                    if kind == ProductKind::Library
                        && (roles
                            .contains(&bray_runtime_interface::RuntimeAbiRole::ProductHostControl)
                            || roles.contains(
                                &bray_runtime_interface::RuntimeAbiRole::ForeignCallbackExecution,
                            )
                            || roles
                                .iter()
                                .copied()
                                .any(super::host::publishes_native_report))
                    {
                        roles.extend([
                            bray_runtime_interface::RuntimeAbiRole::ProductProviderFormation,
                            bray_runtime_interface::RuntimeAbiRole::ProductProviderRoot,
                        ]);
                    }

                    if roles
                        .iter()
                        .copied()
                        .any(super::host::publishes_native_report)
                    {
                        roles.extend([
                            bray_runtime_interface::RuntimeAbiRole::ProviderReferenceAcquire,
                            bray_runtime_interface::RuntimeAbiRole::ProviderReferenceRelease,
                        ]);
                    }

                    let mut capabilities = required_capabilities
                        .iter()
                        .copied()
                        .collect::<BTreeSet<_>>();

                    if product_execution(&host_statics, &native_statics)
                        == Some(bray_symbols::CallableExecution::Asynchronous)
                    {
                        capabilities.insert(RuntimeCapability::CooperativeExecution);
                    }

                    if requires_main_thread_cleanup(&host_statics, &native_statics) {
                        capabilities.insert(RuntimeCapability::MainThreadLane);
                    }

                    library_requirements =
                        self.product_runtime_requirements(
                            runtime,
                            target,
                            &roles,
                            capabilities,
                            source_reachability.as_ref(),
                        )?;

                    Some(&library_requirements)
                }
                None => None,
            };

            let execution = requirements
                .filter(|requirements| {
                    requirements.requires_role(
                        bray_runtime_interface::RuntimeAbiRole::ProductExecutionProvider,
                    )
                })
                .map(|_| {
                    product_execution(&host_statics, &native_statics)
                        .unwrap_or(bray_symbols::CallableExecution::Synchronous)
                });

            let runtime_plan = if let Some(requirements) =
                requirements.filter(|requirements| requirements.requires_implementation())
            {
                Some(
                    runtime
                        .expect("runtime requirements must select a runtime")
                        .plan(
                            super::implementation::runtime_artifact_purpose(kind),
                            requirements,
                        )
                        .map_err(NativeProductPlanningError::InvalidRuntimeSelection)?,
                )
            } else {
                None
            };

            let Some(reachability) = source_reachability.as_ref() else {
                break Ok((
                    host,
                    runtime_plan,
                    host_statics,
                    native_statics,
                    BTreeMap::new(),
                    BTreeMap::new(),
                    execution,
                ));
            };

            let (demands, selected) = self.mapped_product_runtime_demands(
                product,
                reachability,
                options,
                runtime_plan.as_ref(),
                allow_bitcode,
                target,
                cancellation,
            )?;

            let callable_effects =
                self.native_callable_effects(reachability, &selected, runtime, cancellation)?;

            let entries = self.profile_native_product_operation(
                crate::profile::ProfileOperation::NativeHostPreparation,
                || {
                    self.product_static_host_entries(
                        kind,
                        reachability,
                        &callable_effects,
                        runtime_plan.as_ref(),
                        target,
                        cancellation,
                    )
                    .map_err(NativeProductPlanningError::from)
                },
            )?;

            let runtime_dependencies = super::host::native_runtime_static_dependencies(
                &selected,
                runtime_plan.as_ref(),
                target,
            );

            let selected_statics = super::host::native_static_host_entries(
                kind,
                selected.statics(),
                &entries,
                &runtime_dependencies,
            );

            let stable = selected_statics == native_statics
                && entries == host_statics
                && demands
                    .iter()
                    .all(|demand| reachability.demands().binary_search(demand).is_ok());

            native_statics = selected_statics;
            host_statics = entries;

            *source_reachability = Some(
                source_reachability
                    .take()
                    .expect("native host preparation must retain source reachability")
                    .with_demands(demands),
            );

            if stable || (kind == ProductKind::Library && !final_image) {
                break Ok((
                    host,
                    runtime_plan,
                    host_statics,
                    native_statics,
                    callable_effects,
                    runtime_dependencies,
                    execution,
                ));
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "native product preparation keeps each selected contract explicit"
    )]
    pub(super) fn prepare_native_codegen(
        &self,
        product: &ProductIdentity,
        kind: ProductKind,
        final_image: bool,
        source_roots: Vec<ConcreteCodegenRoot>,
        entry_roots: &[ConcreteCodegenInstance],
        runtime: Option<&RuntimeArtifact>,
        required_capabilities: impl IntoIterator<Item = RuntimeCapability>,
        target: &CodegenTarget,
        options: CodegenOptions,
        allow_bitcode: bool,
        cancellation: &CancellationToken,
    ) -> Result<NativeCodegenPreparation, NativeProductPlanningError> {
        if source_roots.is_empty() && kind != ProductKind::Test {
            return Ok(NativeCodegenPreparation {
                native_links: self.native_product_link_requirements(None, cancellation)?,
                host: None,
                runtime: None,
                units: Arc::from([]),
                mappings: Vec::new(),
                host_statics: Vec::new(),
                native_statics: Vec::new(),
                native_main_thread: BTreeSet::new(),
                runtime_dependencies: BTreeMap::new(),
                execution: None,
            });
        }

        let mut source_reachability = if source_roots.is_empty() {
            None
        } else {
            // Reachability owns its Arc-backed roots while preparation retains them for host MIR.
            let reachability = self.profile_native_product_operation(
                crate::profile::ProfileOperation::NativeReachability,
                || {
                    self.codegen_reachability(
                        source_roots.clone(),
                        None,
                        target,
                        options,
                        allow_bitcode,
                        cancellation,
                    )
                },
            )?;

            Some(reachability)
        };

        let (
            host,
            runtime_plan,
            host_statics,
            native_statics,
            callable_effects,
            runtime_dependencies,
            execution,
        ) = self.close_executable_host(
            product,
            kind,
            final_image,
            entry_roots,
            &mut source_reachability,
            runtime,
            required_capabilities,
            target,
            options,
            allow_bitcode,
            cancellation,
        )?;

        let platform_overrides =
            super::link::runtime_platform_services(runtime_plan.as_ref()).collect();

        let reachability = match host.as_ref() {
            Some(host) => {
                let host_mir = self.profile_native_product_operation(
                    crate::profile::ProfileOperation::NativeHostPreparation,
                    || {
                        self.lower_native_host(
                            host,
                            &source_roots,
                            entry_roots,
                            &host_statics,
                            target,
                        )
                    },
                )?;

                let host =
                    ConcreteCodegenInstance::generated(CodegenInstanceKey::non_generic(&host_mir));

                self.profile_native_product_operation(
                    crate::profile::ProfileOperation::NativeReachability,
                    || match source_reachability {
                        Some(source) => self.extend_codegen_reachability(
                            source,
                            [ConcreteCodegenRoot::new(
                                host,
                                NativeDemandReason::HostedRoot,
                            )],
                            (host_mir, source_roots),
                            target,
                            options,
                            allow_bitcode,
                            cancellation,
                        ),
                        None => self.codegen_reachability(
                            [ConcreteCodegenRoot::new(
                                host,
                                NativeDemandReason::HostedRoot,
                            )],
                            Some((host_mir, source_roots)),
                            target,
                            options,
                            allow_bitcode,
                            cancellation,
                        ),
                    },
                )?
            }
            None => source_reachability
                .expect("checked product must retain its selected executable root"),
        };

        let reachability = match host.as_ref() {
            Some(host) => {
                let host_root = reachability
                    .graph()
                    .roots()
                    .first()
                    .expect("generated executable host must be the reachability root")
                    .clone();

                let host_demands = host
                    .requirements()
                    .roles()
                    .iter()
                    .copied()
                    .map(|role| NativeDemand::runtime_role(host_root.clone(), role));

                reachability.with_demands(host_demands)
            }
            None => reachability,
        };

        let roots: BTreeSet<_> = reachability.graph().roots().iter().cloned().collect();

        let units = self.profile_native_product_operation(
            crate::profile::ProfileOperation::NativePartitioning,
            || self.partition_native_codegen(product, kind, &reachability, &roots, cancellation),
        )?;

        let mappings = self.profile_native_product_operation(
            crate::profile::ProfileOperation::NativeMapping,
            || {
                self.map_native_codegen_units(
                    product,
                    &units,
                    host.as_ref(),
                    &platform_overrides,
                    target,
                    &roots,
                    &reachability,
                    options.debug_information() != DebugInformationMode::None,
                    cancellation,
                )
            },
        )?;

        if let Some(profile) = self.state.fact_runtime.profile() {
            profile.set_native_codegen_plan(
                reachability.graph(),
                reachability.demands(),
                host.as_ref(),
                &units,
                &mappings,
            );
        }

        let native_main_thread = if kind == ProductKind::Library {
            callable_effects
                .into_iter()
                .filter_map(|(key, effects)| effects.requires_main_thread.then_some(key))
                .collect()
        } else {
            BTreeSet::new()
        };

        Ok(NativeCodegenPreparation {
            native_links: self
                .native_product_link_requirements(Some(&reachability), cancellation)?,
            host,
            runtime: runtime_plan,
            units,
            mappings,
            host_statics,
            native_statics,
            native_main_thread,
            runtime_dependencies,
            execution,
        })
    }

    fn lower_native_host(
        &self,
        host: &ExecutableHostContract,
        source_roots: &[ConcreteCodegenRoot],
        entry_roots: &[ConcreteCodegenInstance],
        host_statics: &[ProductStaticHostEntry],
        target: &CodegenTarget,
    ) -> Result<bray_ir::MirUnit, NativeProductPlanningError> {
        // Generated host MIR owns its target and host contracts after this query returns.
        let host_target = source_roots.first().map_or_else(
            || {
                bray_ir::MirTargetContract::new(
                    target.profile().clone(),
                    self.selected_target().target().runtime_abi(),
                )
            },
            |root| root.key().target().clone(),
        );

        bray_lowering::lower_executable_host(
            bray_lowering::ExecutableHostLoweringInput::new(
                GENERATED_HOST_UNIT,
                entry_roots
                    .iter()
                    .map(|root| bound_template(root.key()))
                    .collect::<Result<Vec<_>, _>>()?,
                host.clone(),
                host_target,
            )
            .with_statics(
                host_statics
                    .iter()
                    .filter(|entry| {
                        entry.key().duration() == bray_symbols::StaticStorageDuration::Product
                    })
                    .map(ProductStaticHostEntry::lowering_entry),
            ),
        )
        .map_err(NativeProductPlanningError::MirCapacity)
    }

    fn partition_native_codegen(
        &self,
        product: &ProductIdentity,
        kind: ProductKind,
        reachability: &ConcreteCodegenReachability,
        roots: &BTreeSet<CodegenInstanceKey>,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[CodegenUnit]>, NativeProductPlanningError> {
        let completed = self
            .state
            .fact_runtime
            .complete_batch(
                reachability
                    .graph()
                    .instances()
                    .iter()
                    .map(|instance| instance.key().clone()),
                cancellation,
                |key| {
                    self.profile_native_product_operation(
                        crate::profile::ProfileOperation::NativePartitioning,
                        || {
                            let instance = reachability.graph().instance(key)
                                .expect("partition batch keys must come from retained reachability instances");

                            let compatibility = self
                                .codegen_partition_compatibility(
                                    instance,
                                    reachability.instance(instance.key()).expect("retained instance must be concrete"),
                                    product,
                                    roots,
                                    cancellation,
                                )
                                .map_err(NativeProductPlanningError::from)?;

                            Ok(BatchWork::leaf(compatibility))
                        },
                    )
                },
            )
            .map_err(native_batch_error)?;

        let compatibility = completed.into_iter().collect::<BTreeMap<_, _>>();

        // The partitioner receives owned compatibility identities independently of the table.
        let policy = if kind == ProductKind::Library {
            CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION
        } else {
            CodegenPartitionPolicy::NATIVE_BALANCED
        };

        let mut identities = BTreeMap::new();

        for instance in reachability.graph().instances() {
            let mir = instance.mir();

            // Instances share immutable MIR by allocation. Concrete descriptors can
            // differ even when their template-local unit identities are equal.
            let identity = std::ptr::from_ref(mir);

            if let std::collections::btree_map::Entry::Vacant(e) = identities.entry(identity) {
                e.insert(super::mir_content_identity(self, mir)?);
            }
        }

        let partition = partition_codegen_units(
            policy,
            reachability.graph(),
            |instance| compatibility.get(instance.key()).cloned(),
            |mir| {
                *identities
                    .get(&std::ptr::from_ref(mir))
                    .expect("partition MIR identity must be prepared")
            },
        )
        .unwrap_or_else(|cause| panic!("native codegen partition construction failed: {cause:?}"));

        Ok(partition)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "unit mapping requires the complete selected native product context"
    )]
    fn map_native_codegen_units(
        &self,
        product: &ProductIdentity,
        units: &[CodegenUnit],
        host: Option<&ExecutableHostContract>,
        platform_overrides: &BTreeSet<bray_runtime_interface::PlatformServiceRole>,
        target: &CodegenTarget,
        roots: &BTreeSet<CodegenInstanceKey>,
        reachability: &ConcreteCodegenReachability,
        debug_information: bool,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CodegenMappings>, NativeProductPlanningError> {
        let units_by_key = units
            .iter()
            .map(|unit| (unit.key().clone(), unit))
            .collect::<BTreeMap<_, _>>();

        let completed =
            self.state
                .fact_runtime
                .complete_batch(units_by_key.keys().cloned(), cancellation, |key| {
                    self.profile_native_product_operation(
                        crate::profile::ProfileOperation::NativeMapping,
                        || {
                            let unit = units_by_key.get(key).copied().expect(
                                "mapping batch keys must come from the retained codegen units",
                            );

                            let mappings = self
                                .codegen_mappings_for_product(
                                    product,
                                    unit,
                                    host,
                                    platform_overrides,
                                    target,
                                    roots,
                                    reachability,
                                    debug_information,
                                    cancellation,
                                )
                                .map_err(NativeProductPlanningError::from)?;

                            Ok(BatchWork::leaf(mappings))
                        },
                    )
                })
                .map_err(native_batch_error)?;

        let mut completed = completed.into_iter().collect::<BTreeMap<_, _>>();
        let mut mappings = Vec::with_capacity(units.len());

        for unit in units {
            mappings.push(
                completed
                    .remove(unit.key())
                    .expect("completed mapping batch must publish every retained codegen unit"),
            );
        }

        assert!(
            completed.is_empty(),
            "mapping batch must publish only retained codegen units"
        );

        Ok(mappings)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn concrete_completion_metadata_participates_in_partition_identity() {
        let compilation = crate::test_support::compilation(
            r#"
            module app;

            public struct Blocking
            {
                destruct()
                    requires(blocking_execution())
                {
                }
            }

            public struct Computing
            {
                destruct()
                    requires(compute_execution())
                {
                }
            }

            async func identity<T>(pos value: T) -> T
            {
                return value;
            }

            public async func blocking(pos value: Blocking) -> Blocking
                requires(blocking_execution())
            {
                return await identity<Blocking>(value);
            }

            public async func computing(pos value: Computing) -> Computing
                requires(compute_execution())
            {
                return await identity<Computing>(value);
            }
        "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let target = compilation
            .selected_target()
            .target()
            .codegen_target()
            .expect("fixture target must support code generation");

        let semantics = compilation
            .product_semantics()
            .expect("fixture product semantics must resolve");

        let cancellation = &compilation.state.cancellation;

        let roots = compilation
            .product_root_instances(semantics.value(), None, &target, cancellation)
            .expect("fixture product roots must resolve");

        let keys = roots.iter().map(|root| root.key().clone()).collect();

        let graph = compilation
            .codegen_reachability(
                roots,
                None,
                &target,
                bray_codegen::CodegenOptions::default(),
                false,
                cancellation,
            )
            .expect("fixture product must resolve code-generation reachability");

        let product =
            bray_symbols::ProductIdentity::try_new(crate::test_support::package_identity(), "test")
                .expect("fixture product identity must be valid");

        let units = compilation
            .partition_native_codegen(
                &product,
                bray_symbols::ProductKind::Library,
                &graph,
                &keys,
                cancellation,
            )
            .expect("fixture `partition_native_codegen` call must succeed");

        let frames = graph
            .graph()
            .instances()
            .iter()
            .filter(|instance| instance.mir().frame_descriptor().is_some())
            .collect::<Vec<_>>();

        assert!(
            frames.iter().any(|left| frames.iter().any(|right| {
                left.mir().unit() == right.mir().unit()
                    && left.mir().frame_descriptor() != right.mir().frame_descriptor()
            })),
            "fixture must exercise different concrete descriptors for one template"
        );

        for unit in units.iter() {
            bray_codegen::CodegenUnit::try_from_key(
                unit.key(),
                unit.instances().iter().cloned(),
                |mir| {
                    super::super::mir_content_identity(&compilation, mir)
                        .expect("fixture `super::super::mir_content_identity` call must succeed")
                },
            )
            .expect("planned identity must include each concrete descriptor's actual content");
        }
    }
}
