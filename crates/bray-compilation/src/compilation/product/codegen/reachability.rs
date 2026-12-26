use std::collections::{BTreeMap, BTreeSet};
use std::hash::Hash;
use std::sync::Arc;

use bray_base::StableDigestHasher;
use bray_codegen::{
    CodegenInstance, CodegenInstanceDependency, CodegenInstanceKey, CodegenOptions, CodegenReachabilityBuilder,
    CodegenTarget, CodegenWork, OptimizationLevel,
};
use bray_ir::{MirUnit, MirUnitId, MirUnitKey};

use super::super::super::{CodegenPreparationError, Compilation};
use super::super::error::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use super::super::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use super::error::{NativeProductPlanningError, native_batch_error};
use super::inlining::{ConcreteMirQueries, inline_site_policy};
use super::reuse::SelectedNativeUnit;
use super::{ConcreteCodegenDemand, ConcreteCodegenRoot, NativeDemand};
use crate::fact::{BatchWork, CancellationToken, CompilationFactKey, FactQueryError, OptimizedMirQueryKey};

/// The most work of a library function and everything it calls that an optimized product generates itself.
///
/// The backend can fit such a function to its calls. The machine code of the library serves every larger function.
const GENERATED_LIBRARY_FUNCTION_BOUND: CodegenWork = CodegenWork::new(4_096);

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
    execution_requirements: BTreeMap<CodegenInstanceKey, &'static [bray_runtime_interface::ExecutionLaneRequirement]>,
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

    demands.extend(roots.iter().map(|root| NativeDemand::root(root.key().clone(), root.reason())));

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

        if let ReachabilityEvaluation::Instance { demands: dependencies, .. } = &evaluation {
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
                ReachabilityEvaluation::Instance { instance, .. } => builder.push_instance(instance),
            }
            .unwrap_or_else(|cause| panic!("native InvalidReachability construction failed: {cause:?}"));
        }
    }

    if let Some(key) = evaluations.keys().next() {
        panic!(
            "product Conflict construction failed: context={:?}, data={:?}",
            key,
            ProductDataKind::ReachabilityEvaluation
        );
    }

    let graph = builder
        .finish()
        .unwrap_or_else(|cause| panic!("native InvalidReachability construction failed: {cause:?}"));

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
    /// Returns the body of a concrete instance before optimization.
    fn concrete_mir(
        &self,
        realization: &ConcreteCodegenInstance,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, CodegenPreparationError> {
        let key = realization.key();
        let unit = MirUnitId::new(0);

        match key.template() {
            MirUnitKey::Predicate(_) => self.codegen_predicate_mir(realization, unit, cancellation),
            MirUnitKey::CompilerProvidedCallable(_) => {
                self.codegen_compiler_provided_mir(realization, unit, cancellation)
            }
            _ => match realization.generated_lifecycle_reference() {
                Some(reference) => self.codegen_generated_lifecycle_mir(key, reference, unit, cancellation),
                None => self.codegen_body_mir(key, cancellation),
            },
        }
    }

    /// Returns the optimized body of a concrete instance. Only a generated host brings its own body.
    pub(super) fn optimized_mir_for_plan(
        &self,
        realization: &ConcreteCodegenInstance,
        host: Option<&MirUnit>,
        options: CodegenOptions,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, CodegenPreparationError> {
        let host_content = host.map(|host| {
            let mut hasher = StableDigestHasher::new();

            host.hash(&mut hasher);

            hasher.finalize()
        });

        let key = OptimizedMirQueryKey::new(realization.key().clone(), options, host_content);

        let cell = self.state.optimized_mir.cell(key.clone());

        let result = cell.get_or_compute_requested(
            &self.state.fact_runtime,
            CompilationFactKey::OptimizedMir(Arc::new(key)),
            cancellation,
            |cancellation| {
                let optimized = match options.optimization() {
                    OptimizationLevel::None | OptimizationLevel::Basic => match host {
                        Some(host) => self.prepared_mir(realization, host, options, target, cancellation),
                        None if realization.key().completes_directly() => {
                            self.directly_completing_mir(realization, options, target, cancellation)
                        }
                        None => self
                            .concrete_mir(realization, cancellation)
                            .and_then(|raw| self.prepared_mir(realization, &raw, options, target, cancellation)),
                    },
                    OptimizationLevel::Full => {
                        let basic = options.with_optimization(OptimizationLevel::Basic);

                        // Preparation belongs to the shared Basic query.
                        self.optimized_mir_for_plan(realization, host, basic, target, cancellation)
                            .and_then(|base| {
                                let completed =
                                    self.with_direct_completions(realization, &base, options, target, cancellation)?;

                                let base = completed.unwrap_or(base);

                                let Some(policy) = inline_site_policy(options) else {
                                    return Ok(base);
                                };

                                let context = ConcreteMirQueries::new(self, target, options, cancellation)?;

                                match bray_lowering::inline_concrete_mir(&context, realization, &base, policy)? {
                                    Some(inlined) => {
                                        bray_lowering::simplify_concrete_mir(&context, realization, &inlined)
                                    }
                                    None => Ok(base),
                                }
                            })
                            .and_then(|mir| {
                                bray_lowering::join_moved_slots(mir).map_err(CodegenPreparationError::MirCapacity)
                            })
                    }
                };

                Ok(optimized.map(Arc::new))
            },
        )?;

        result.as_ref().map(|mir| mir.as_ref().clone()).map_err(Clone::clone)
    }

    /// Whether an optimized product generates a library function again instead of linking the code of the library.
    fn generates_library_function(
        &self,
        realization: &ConcreteCodegenInstance,
        options: CodegenOptions,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<bool, CodegenPreparationError> {
        // A static keeps the one storage that the library defines for it.
        if inline_site_policy(options).is_none() || realization.key().template().belongs_to_static() {
            return Ok(false);
        }

        let options = options.with_optimization(OptimizationLevel::Basic);
        let mut remaining = GENERATED_LIBRARY_FUNCTION_BOUND.units();
        let mut seen = BTreeSet::from([realization.key().clone()]);
        let mut functions = vec![realization.clone()];

        while let Some(function) = functions.pop() {
            let mir = self.optimized_mir_for_plan(&function, None, options, target, cancellation)?;

            let Some(rest) = remaining.checked_sub(CodegenWork::of_body(&mir).units()) else {
                return Ok(false);
            };

            // A frame has symbols and a descriptor of its own, so little of its code fits itself to one call.
            if mir.frame_descriptor().is_some() {
                return Ok(false);
            }

            remaining = rest;

            functions.extend(
                self.concrete_codegen_dependencies_for_mir(&function, &mir, target, cancellation)?
                    .iter()
                    .map(ConcreteCodegenDemand::instance)
                    .filter(|callee| {
                        let template = callee.key().template();

                        !template.belongs_to_static()
                            && !matches!(
                                template,
                                MirUnitKey::ExternalCallable(_) | MirUnitKey::ExternalRuntimeDefault(_)
                            )
                    })
                    // The walk outlives the demands of each body.
                    .filter(|callee| seen.insert(callee.key().clone()))
                    .cloned(),
            );
        }

        Ok(true)
    }

    /// Expands the lifecycle operations of a body and simplifies it as far as the options ask for.
    fn prepared_mir(
        &self,
        realization: &ConcreteCodegenInstance,
        raw: &MirUnit,
        options: CodegenOptions,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, CodegenPreparationError> {
        let synchronous = raw
            .cleanup_continuation()
            .map(|_| bray_lowering::synchronous_body(raw))
            .transpose()
            .map_err(CodegenPreparationError::MirCapacity)?;

        let raw = synchronous.as_ref().unwrap_or(raw);

        let crossing = self.expand_boundary_mir(realization, raw, cancellation)?;
        let raw = crossing.as_ref().unwrap_or(raw);

        let empty = self.empty_outgoing_operations(realization, raw, target, cancellation)?;

        let admitted = bray_lowering::resolve_empty_admissions(raw, &empty)?;
        let raw = admitted.as_ref().unwrap_or(raw);

        let expanded = self.expand_lifecycle_mir(realization, raw, cancellation)?;
        let raw = expanded.as_ref().unwrap_or(raw);

        // The expansion adds discharges of its own, so the roles are selected after it.
        let waiting = self.waiting_outgoing_operations(realization, raw, cancellation)?;

        // The unexpanded body is shared with other options.
        let secured = (!waiting.is_empty()).then(|| bray_lowering::with_waiting_owners(raw.clone(), &waiting));
        let raw = secured.as_ref().unwrap_or(raw);

        if options.optimization() == OptimizationLevel::None {
            return Ok(raw.clone());
        }

        let context = ConcreteMirQueries::new(self, target, options, cancellation)?;

        bray_lowering::simplify_concrete_mir(&context, realization, raw)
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
        self.codegen_reachability_from(roots, generated_host, None, target, options, allow_bitcode, cancellation)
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

        let generated_host =
            generated_host.map(|(mir, source_roots)| (CodegenInstanceKey::non_generic(&mir), mir, source_roots));

        let builder = match previous.as_ref() {
            Some(previous) => CodegenReachabilityBuilder::try_extend(previous.graph(), root_keys),
            None => CodegenReachabilityBuilder::try_new(root_keys),
        }
        .unwrap_or_else(|cause| panic!("native InvalidReachability construction failed: {cause:?}"));

        let discover = |bodies: CodegenOptions, roots: Vec<ConcreteCodegenInstance>| {
            self.state
                .fact_runtime
                .complete_batch(roots, cancellation, |realization| {
                    self.profile_native_product_operation(bray_profile::ProfileOperation::NativeReachability, || {
                        cancellation.check()?;

                        let key = realization.key();

                        if matches!(
                            key.template(),
                            MirUnitKey::ExternalCallable(_) | MirUnitKey::ExternalRuntimeDefault(_)
                        ) {
                            return Ok(BatchWork::leaf(ReachabilityEvaluation::External(None)));
                        }

                        if let Some(selected) =
                            self.selected_imported_native_unit(key, options, allow_bitcode, cancellation)?
                            && !self.generates_library_function(realization, options, target, cancellation)?
                        {
                            return Ok(BatchWork::leaf(ReachabilityEvaluation::External(Some(selected))));
                        }

                        let host = generated_host
                            .as_ref()
                            .and_then(|(host_key, mir, _)| (key == host_key).then_some(mir));

                        let mir = self.optimized_mir_for_plan(realization, host, bodies, target, cancellation)?;

                        let mut concrete_dependencies =
                            self.concrete_codegen_dependencies_for_mir(realization, &mir, target, cancellation)?;

                        if let Some((host_key, _, source_roots)) = &generated_host
                            && key == host_key
                        {
                            for root in source_roots {
                                concrete_dependencies
                                    .push(ConcreteCodegenDemand::definition(root.instance().clone(), root.reason()));
                            }
                        }

                        concrete_dependencies.sort_unstable();
                        concrete_dependencies.dedup();

                        let dependencies = concrete_dependencies
                            .iter()
                            .map(|dependency| {
                                CodegenInstanceDependency::new(dependency.scheduling(), dependency.key().clone())
                            })
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect::<Vec<_>>();

                        let instance =
                            CodegenInstance::try_new(key.clone(), mir, dependencies).unwrap_or_else(|cause| {
                                panic!("native InvalidCodegenInstance construction failed: {cause:?}")
                            });

                        let scheduled = concrete_dependencies
                            .iter()
                            .filter(|dependency| {
                                previous
                                    .as_ref()
                                    .is_none_or(|previous| previous.instance(dependency.key()).is_none())
                            })
                            .map(ConcreteCodegenDemand::instance)
                            .cloned()
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect::<Vec<_>>();

                        Ok(BatchWork::new(
                            ReachabilityEvaluation::Instance { instance, demands: concrete_dependencies },
                            scheduled,
                        ))
                    })
                })
                .map_err(native_batch_error)
        };

        // Inlining asks for the bodies of the functions that a body calls one after the other. Discovering them first
        // prepares them on all workers.
        if inline_site_policy(options).is_some() {
            discover(options.with_optimization(OptimizationLevel::Basic), root_instances.clone())?;
        }

        let mut completed = discover(options, root_instances)?;

        let current = completed.iter().filter_map(|(owner, evaluation)| match evaluation {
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

        let cancellation_free = crate::compilation::product::realization::cancellation_free_lifecycles(
            instances,
            self.semantic_value_store()?,
        );

        for (_, evaluation) in &mut completed {
            if let ReachabilityEvaluation::Instance { instance, .. } = evaluation
                && let Some(requirements) = requirements.get(instance.key())
                && !requirements.is_empty()
            {
                // Concrete metadata owns the descriptor while all immutable MIR tables stay shared.
                let mir = bray_lowering::with_frame_execution_requirements(instance.mir().clone(), requirements);

                // The graph publishes the realized immutable descriptor to all downstream consumers.
                *instance = instance.clone().with_realized_mir(mir);
            }
        }

        finish_codegen_reachability(builder, previous, &roots, completed, helper_requirements, cancellation_free)
    }

    #[cfg(test)]
    pub(in crate::compilation) fn codegen_graph_for_test(
        &self,
    ) -> Result<bray_codegen::CodegenReachability, NativeProductPlanningError> {
        let target = self.selected_target().codegen_target().map_err(FactQueryError::from)?;

        let semantic = self.product_semantics()?;

        let roots = self.product_root_instances(semantic.value(), None, &target, &self.state.cancellation)?;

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
        Ok(self
            .codegen_graph_for_test()?
            .instances()
            .iter()
            .filter(|instance| selected(instance.key().template()))
            .inspect(|instance| {
                assert_eq!(
                    instance.mir().validate(),
                    Ok(()),
                    "generated MIR must satisfy its phase contract: {:?}",
                    instance.key()
                )
            })
            .count())
    }
}
