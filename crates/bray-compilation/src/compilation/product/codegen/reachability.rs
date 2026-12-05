use std::collections::{BTreeMap, BTreeSet};
use std::hash::Hash;
use std::sync::Arc;

use bray_base::StableDigestHasher;
use bray_codegen::{
    CodegenInstance, CodegenInstanceDependency, CodegenInstanceKey, CodegenOptions,
    CodegenReachabilityBuilder, CodegenTarget, OptimizationLevel,
};
use bray_ir::{MirUnit, MirUnitId, MirUnitKey};

use super::super::super::{CodegenPreparationError, Compilation};
use super::super::error::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use super::super::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use super::error::{NativeProductPlanningError, native_batch_error};
use super::inlining::{ConcreteMirQueries, inline_site_policy};
use super::reuse::SelectedNativeUnit;
use super::{ConcreteCodegenDemand, ConcreteCodegenRoot, NativeDemand};
use crate::fact::{
    BatchWork, CancellationToken, CompilationFactKey, FactQueryError, OptimizedMirQueryKey,
};

enum ReachabilityEvaluation {
    External(Option<SelectedNativeUnit>),
    Instance {
        instance: CodegenInstance,
        demands: Vec<ConcreteCodegenDemand>,
    },
}

fn finish_codegen_reachability(
    mut builder: CodegenReachabilityBuilder,
    previous: Option<ConcreteCodegenReachability>,
    roots: &[ConcreteCodegenRoot],
    completed: Vec<(ConcreteCodegenInstance, ReachabilityEvaluation)>,
    execution_requirements: BTreeMap<
        CodegenInstanceKey,
        &'static [bray_runtime_interface::ExecutionLaneRequirement],
    >,
    cancellation_free: BTreeSet<CodegenInstanceKey>,
) -> Result<ConcreteCodegenReachability, NativeProductPlanningError> {
    let (mut realizations, mut demands, mut selected_native) = match previous {
        Some(previous) => {
            let (_, realizations, previous_demands, selected_native) = previous.into_parts();

            let demands = previous_demands
                .iter()
                .filter(|demand| demand.predecessor().is_some())
                .cloned()
                .collect::<BTreeSet<_>>();

            (realizations, demands, selected_native)
        }
        None => (BTreeMap::new(), BTreeSet::new(), BTreeMap::new()),
    };

    let mut evaluations = BTreeMap::new();

    demands.extend(
        roots
            .iter()
            .map(|root| NativeDemand::root(root.key().clone(), root.reason())),
    );

    for (realization, evaluation) in completed {
        let key = realization.key().clone();

        match realizations.entry(key.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(realization);
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                if entry.get() != &realization {
                    panic!(
                        "product Conflict construction failed: context={:?}, data={:?}",
                        key,
                        ProductDataKind::ReachabilityRealization
                    );
                }
            }
        }

        if let ReachabilityEvaluation::Instance {
            demands: dependencies,
            ..
        } = &evaluation
        {
            demands.extend(dependencies.iter().map(|dependency| {
                NativeDemand::dependency(key.clone(), dependency.key().clone(), dependency.reason())
            }));
        }

        if evaluations.insert(key.clone(), evaluation).is_some() {
            panic!(
                "product Conflict construction failed: context={:?}, data={:?}",
                key,
                ProductDataKind::ReachabilityEvaluation
            );
        }
    }

    loop {
        let frontier = builder.take_frontier();

        if frontier.is_empty() {
            break;
        }

        for key in frontier.iter() {
            let evaluation = evaluations.remove(key).ok_or_else(|| {
                FactQueryError::from(ProductQueryFailure::missing(
                    ProductQueryContext::Instance(key.clone()),
                    ProductDataKind::ReachabilityEvaluation,
                ))
            })?;

            match evaluation {
                ReachabilityEvaluation::External(selected) => {
                    if let Some(selected) = selected {
                        selected_native.insert(key.clone(), selected);
                    }

                    builder.push_external(key.clone())
                }
                ReachabilityEvaluation::Instance { instance, .. } => {
                    builder.push_instance(instance)
                }
            }
            .unwrap_or_else(|cause| {
                panic!("native InvalidReachability construction failed: {cause:?}")
            });
        }
    }

    if let Some(key) = evaluations.keys().next() {
        panic!(
            "product Conflict construction failed: context={:?}, data={:?}",
            key,
            ProductDataKind::ReachabilityEvaluation
        );
    }

    let graph = builder.finish().unwrap_or_else(|cause| {
        panic!("native InvalidReachability construction failed: {cause:?}")
    });

    Ok(ConcreteCodegenReachability::new(
        execution_requirements,
        cancellation_free,
        graph,
        realizations,
        demands.into_iter().collect::<Vec<_>>(),
        selected_native,
    ))
}

impl Compilation {
    pub(super) fn optimized_mir_for_plan(
        &self,
        realization: &ConcreteCodegenInstance,
        raw: &MirUnit,
        options: CodegenOptions,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, CodegenPreparationError> {
        let mut hasher = StableDigestHasher::new();

        raw.hash(&mut hasher);

        let key = OptimizedMirQueryKey::new(
            realization.key().clone(),
            raw.unit(),
            options,
            hasher.finalize(),
        );

        let cell = self.state.optimized_mir.cell(key.clone())?;

        let result = cell.get_or_compute_requested(
            &self.state.fact_runtime,
            CompilationFactKey::OptimizedMir(Arc::new(key)),
            cancellation,
            |cancellation| {
                let optimized = match options.optimization() {
                    OptimizationLevel::None | OptimizationLevel::Basic => {
                        let synchronous = raw
                            .cleanup_continuation()
                            .map(|_| bray_lowering::synchronous_body(raw))
                            .transpose()
                            .map_err(CodegenPreparationError::MirCapacity);

                        synchronous.and_then(|synchronous| {
                            let raw = synchronous.as_ref().unwrap_or(raw);

                            let empty = self.empty_outgoing_operations(
                                realization,
                                raw,
                                target,
                                cancellation,
                            )?;

                            let admitted = bray_lowering::resolve_empty_admissions(raw, &empty)?;
                            let raw = admitted.as_ref().unwrap_or(raw);

                            self.expand_lifecycle_mir(realization, raw, cancellation)
                                .and_then(|expanded| {
                                    let raw = expanded.as_ref().unwrap_or(raw);

                                    if options.optimization() == OptimizationLevel::Basic {
                                        let context = ConcreteMirQueries::new(
                                            self,
                                            target,
                                            options,
                                            cancellation,
                                        )?;

                                        bray_lowering::simplify_concrete_mir(
                                            &context,
                                            realization,
                                            raw,
                                        )
                                    } else {
                                        Ok(raw.clone())
                                    }
                                })
                        })
                    }
                    OptimizationLevel::Full => {
                        let basic = options.with_optimization(OptimizationLevel::Basic);

                        // Preparation belongs to the shared Basic query, keyed by the original template.
                        self.optimized_mir_for_plan(realization, raw, basic, target, cancellation)
                            .and_then(|base| {
                                let Some(policy) = inline_site_policy(options) else {
                                    return Ok(base);
                                };

                                let context =
                                    ConcreteMirQueries::new(self, target, options, cancellation)?;

                                match bray_lowering::inline_concrete_mir(
                                    &context,
                                    realization,
                                    &base,
                                    policy,
                                )? {
                                    Some(inlined) => bray_lowering::simplify_concrete_mir(
                                        &context,
                                        realization,
                                        &inlined,
                                    ),
                                    None => Ok(base),
                                }
                            })
                    }
                };

                Ok(optimized.map(Arc::new))
            },
        )?;

        result
            .as_ref()
            .map(|mir| mir.as_ref().clone())
            .map_err(Clone::clone)
    }

    pub(super) fn codegen_reachability(
        &self,
        roots: impl IntoIterator<Item = ConcreteCodegenRoot>,
        generated_host: Option<(MirUnit, Vec<ConcreteCodegenRoot>)>,
        target: &CodegenTarget,
        options: CodegenOptions,
        allow_bitcode: bool,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenReachability, NativeProductPlanningError> {
        self.codegen_reachability_from(
            roots,
            generated_host,
            None,
            target,
            options,
            allow_bitcode,
            cancellation,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "reachability extension joins prior closure, new roots and host, target, options, and native route"
    )]
    pub(super) fn extend_codegen_reachability(
        &self,
        previous: ConcreteCodegenReachability,
        roots: impl IntoIterator<Item = ConcreteCodegenRoot>,
        generated_host: (MirUnit, Vec<ConcreteCodegenRoot>),
        target: &CodegenTarget,
        options: CodegenOptions,
        allow_bitcode: bool,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenReachability, NativeProductPlanningError> {
        self.codegen_reachability_from(
            roots,
            Some(generated_host),
            Some(previous),
            target,
            options,
            allow_bitcode,
            cancellation,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "reachability construction joins roots, optional host and prior closure, target, options, and native route"
    )]
    fn codegen_reachability_from(
        &self,
        roots: impl IntoIterator<Item = ConcreteCodegenRoot>,
        generated_host: Option<(MirUnit, Vec<ConcreteCodegenRoot>)>,
        previous: Option<ConcreteCodegenReachability>,
        target: &CodegenTarget,
        options: CodegenOptions,
        allow_bitcode: bool,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenReachability, NativeProductPlanningError> {
        let roots: Vec<_> = roots.into_iter().collect();

        let root_instances = roots
            .iter()
            .map(ConcreteCodegenRoot::instance)
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();

        let root_keys = root_instances
            .iter()
            .map(ConcreteCodegenInstance::key)
            .cloned()
            .collect::<Vec<_>>();

        let generated_host = generated_host
            .map(|(mir, source_roots)| (CodegenInstanceKey::non_generic(&mir), mir, source_roots));

        let builder = match previous.as_ref() {
            Some(previous) => CodegenReachabilityBuilder::try_extend(previous.graph(), root_keys),
            None => CodegenReachabilityBuilder::try_new(root_keys),
        }
        .unwrap_or_else(|cause| {
            panic!("native InvalidReachability construction failed: {cause:?}")
        });

        let mut completed = self
            .state
            .fact_runtime
            .complete_batch(root_instances, cancellation, |realization| {
                self.profile_native_product_operation(
                    crate::profile::ProfileOperation::NativeReachability,
                    || {
                        cancellation.check()?;

                        let key = realization.key();

                        if matches!(
                            key.template(),
                            MirUnitKey::ExternalCallable(_) | MirUnitKey::ExternalRuntimeDefault(_)
                        ) {
                            return Ok(BatchWork::leaf(ReachabilityEvaluation::External(None)));
                        }

                        if let Some(selected) = self.selected_imported_native_unit(
                            key,
                            options,
                            allow_bitcode,
                            cancellation,
                        )? {
                            return Ok(BatchWork::leaf(ReachabilityEvaluation::External(Some(
                                selected,
                            ))));
                        }

                        let mir = if let Some((host_key, host_mir, _)) = &generated_host
                            && key == host_key
                        {
                            host_mir.clone()
                        } else if matches!(key.template(), MirUnitKey::Predicate(_)) {
                            self.codegen_predicate_mir(
                                realization,
                                MirUnitId::new(0),
                                cancellation,
                            )?
                        } else if matches!(key.template(), MirUnitKey::CompilerProvidedCallable(_))
                        {
                            self.codegen_compiler_provided_mir(
                                realization,
                                MirUnitId::new(0),
                                cancellation,
                            )?
                        } else {
                            match realization.generated_lifecycle_reference() {
                                Some(reference) => self.codegen_generated_lifecycle_mir(
                                    key,
                                    reference,
                                    MirUnitId::new(0),
                                    cancellation,
                                ),
                                None => self.codegen_mir_for_plan(
                                    key,
                                    MirUnitId::new(0),
                                    None,
                                    cancellation,
                                ),
                            }?
                        };

                        let mir = self.optimized_mir_for_plan(
                            realization,
                            &mir,
                            options,
                            target,
                            cancellation,
                        )?;

                        let mut concrete_dependencies = self
                            .concrete_codegen_dependencies_for_mir(
                                realization,
                                &mir,
                                target,
                                cancellation,
                            )?;

                        if let Some((host_key, _, source_roots)) = &generated_host
                            && key == host_key
                        {
                            for root in source_roots {
                                concrete_dependencies.push(ConcreteCodegenDemand::definition(
                                    root.instance().clone(),
                                    root.reason(),
                                ));
                            }
                        }

                        concrete_dependencies.sort_unstable();
                        concrete_dependencies.dedup();

                        let dependencies = concrete_dependencies
                            .iter()
                            .map(|dependency| {
                                CodegenInstanceDependency::new(
                                    dependency.scheduling(),
                                    dependency.key().clone(),
                                )
                            })
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect::<Vec<_>>();

                        let instance = CodegenInstance::try_new(key.clone(), mir, dependencies)
                            .unwrap_or_else(|cause| {
                                panic!(
                                    "native InvalidCodegenInstance construction failed: {cause:?}"
                                )
                            });

                        let scheduled = concrete_dependencies
                            .iter()
                            .filter(|dependency| {
                                previous.as_ref().is_none_or(|previous| {
                                    previous.instance(dependency.key()).is_none()
                                })
                            })
                            .map(ConcreteCodegenDemand::instance)
                            .cloned()
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect::<Vec<_>>();

                        Ok(BatchWork::new(
                            ReachabilityEvaluation::Instance {
                                instance,
                                demands: concrete_dependencies,
                            },
                            scheduled,
                        ))
                    },
                )
            })
            .map_err(native_batch_error)?;

        let current = completed
            .iter()
            .filter_map(|(owner, evaluation)| match evaluation {
                ReachabilityEvaluation::Instance { instance, .. } => Some((instance, owner)),
                ReachabilityEvaluation::External(_) => None,
            });

        let retained = previous.iter().flat_map(|previous| {
            previous.graph().instances().iter().map(|instance| {
                (
                    instance,
                    previous
                        .instance(instance.key())
                        .expect("retained instance has its realization"),
                )
            })
        });

        let instances = current.chain(retained).collect::<Vec<_>>();

        let (requirements, helper_requirements) =
            self.frame_execution_requirements(instances.iter().copied(), target, cancellation)?;

        let cancellation_free =
            crate::compilation::product::realization::cancellation_free_lifecycles(instances);

        for (_, evaluation) in &mut completed {
            if let ReachabilityEvaluation::Instance { instance, .. } = evaluation
                && let Some(requirements) = requirements.get(instance.key())
                && !requirements.is_empty()
            {
                // Concrete metadata owns the descriptor while all immutable MIR tables stay shared.
                let mir = bray_lowering::with_frame_execution_requirements(
                    instance.mir().clone(),
                    requirements,
                );

                // The graph publishes the realized immutable descriptor to all downstream consumers.
                *instance = instance.clone().with_realized_mir(mir);
            }
        }

        finish_codegen_reachability(
            builder,
            previous,
            &roots,
            completed,
            helper_requirements,
            cancellation_free,
        )
    }

    #[cfg(test)]
    pub(in crate::compilation) fn codegen_graph_for_test(
        &self,
    ) -> Result<bray_codegen::CodegenReachability, NativeProductPlanningError> {
        let target = self
            .selected_target()
            .target()
            .codegen_target()
            .map_err(FactQueryError::from)?;

        let semantic = self.product_semantics()?;

        let roots =
            self.product_root_instances(semantic.value(), None, &target, &self.state.cancellation)?;

        let reachability = self.codegen_reachability(
            roots,
            None,
            &target,
            CodegenOptions::default(),
            false,
            &self.state.cancellation,
        )?;

        Ok(reachability.graph().clone())
    }

    #[cfg(test)]
    pub(in crate::compilation) fn codegen_instance_count_for_test(
        &self,
        mut selected: impl FnMut(&MirUnitKey) -> bool,
    ) -> Result<usize, NativeProductPlanningError> {
        Ok(self.codegen_graph_for_test()?
            .instances()
            .iter()
            .filter(|instance| selected(instance.key().template()))
            .inspect(|instance| {
                assert!(
                    instance.mir().is_valid(),
                    "generated MIR must satisfy its phase contract: {:?}",
                    instance.key()
                )
            })
            .count())
    }
}
