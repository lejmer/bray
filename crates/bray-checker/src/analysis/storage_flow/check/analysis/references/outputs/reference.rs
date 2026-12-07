use bray_bound_tree::{BoundCallReference, BoundExecutionSite, StorageObservedTarget};
use bray_symbols::DependencySubjectRoot;
use std::collections::BTreeMap;

use super::super::super::core::StorageFlowCollector;
use super::staging::InvocationOutputs;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Place, Source, Target};
use crate::analysis::storage_flow::model::StorageFlowState;
use crate::storage::storage_projections;

/// One reference output that a call stages at its destination.
#[derive(Clone)]
struct StagedReference<'output> {
    occurrence: BoundExecutionSite,
    destination: Target,
    /// The logical place that the destination names, if any.
    logical: Option<&'output Place>,
    ty: bray_symbols::TypeId,
    reference: &'output bray_bound_tree::BoundCallReference,
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn stage_invocation_reference(
        &self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        reference: &BoundCallReference,
        returned_referents: Option<&mut BTreeMap<Place, StorageObservedTarget>>,
    ) {
        let relation = reference.relation();
        let output = relation.exit();
        let root = output.subject_root();
        let storage = invocation.storage();

        let Some((ty, path)) = storage.subject(output) else {
            return;
        };

        let writes = match invocation {
            InvocationOutputs::Call { .. } | InvocationOutputs::Frame { .. } => {
                root == DependencySubjectRoot::Result || !path.steps().is_empty()
            }
            InvocationOutputs::Lifecycle { .. } => {
                root == DependencySubjectRoot::Receiver && !output.projections().is_empty()
            }
        };

        let observed = returned_referents.and_then(|referents| {
            if !relation.is_exact()
                || relation.kind() != bray_symbols::DependencyReferenceKind::Borrow
                || relation.entry() != Some(output)
                || relation.dereferences() != 0
                || !relation.target_projections().is_empty()
            {
                return None;
            }

            self.invocation_place(occurrence, root)?.access_id(self.storage)?;

            let path = self.invocation_logical_path(occurrence, output)?;

            let pointee = crate::representation::borrow_target_type(self.request.semantic_values(), ty)
                .expect("a checked borrow relation binds a borrow type");

            Some((referents, path, pointee))
        });

        let sources = if writes || observed.is_some() {
            relation
                .entry()
                .and_then(|entry| self.output_sources(state, occurrence, invocation, entry))
        } else {
            None
        };

        let pointer_regions = (writes && sources.is_none())
            .then(|| {
                relation
                    .entry()
                    .and_then(|entry| self.output_pointer_regions(state, occurrence, invocation, entry))
            })
            .flatten();

        if let Some((referents, path, pointee)) = observed
            && let Some([source]) = sources.as_deref()
            && let Some(targets) = source.targets(&state.memory)
            && let [target] = targets.as_slice()
        {
            referents.insert(path, StorageObservedTarget::borrowed(target.clone(), pointee));
        }

        if !writes {
            return;
        }

        let Some(destinations) = self.output_locations(state, occurrence, invocation, output, path, true) else {
            if let Some(root) = self.output_root(occurrence, invocation, root) {
                state.memory.stage_whole_sources(occurrence, root, [], false, false);
            }

            return;
        };

        let logical = self.output_logical_path(occurrence, invocation, output, path);

        let allocation = relation.allocation().and_then(|allocation| {
            let (_, path) = storage.subject(allocation)?;

            let allocation = self.output_logical_path(occurrence, invocation, allocation, path)?;

            let projections = storage_projections(self.request.semantic_values(), relation.target_projections())
                .expect("prepared allocation projections remain available");

            Some((allocation, projections))
        });

        let definite = matches!(destinations.as_slice(), [destination] if destination.is_exact());

        for destination in destinations {
            let logical = logical.clone().or_else(|| destination.inline_state_path());

            if relation.source_subject().is_none() {
                self.stage_independent_reference(
                    &mut state.memory,
                    occurrence,
                    destination.clone(),
                    logical,
                    reference,
                );
            } else if let Some((allocation, projections)) = &allocation {
                state.memory.stage_allocation_reference(
                    occurrence,
                    destination.clone(),
                    allocation.clone(),
                    projections,
                    relation.provenance(),
                );
            } else if relation.allocation().is_some() {
                state.memory.stage_unknown(occurrence, destination.clone());
            } else {
                let staged = StagedReference {
                    occurrence,
                    destination: destination.clone(),
                    logical: logical.as_ref(),
                    ty,
                    reference,
                };

                self.stage_reference_sources(
                    &mut state.memory,
                    staged,
                    sources.iter().flatten().cloned(),
                    pointer_regions.as_deref(),
                );
            }

            if !definite {
                state.memory.include_unwritten_reference(occurrence, &destination);
            }
        }
    }

    fn stage_independent_reference(
        &self,
        memory: &mut crate::analysis::storage_flow::memory::State,
        occurrence: BoundExecutionSite,
        destination: Target,
        logical: Option<Place>,
        reference: &bray_bound_tree::BoundCallReference,
    ) {
        if reference.relation().is_no_payload() {
            memory.stage_no_payload_alternative(occurrence, destination);
        } else if reference.relation().is_empty_reference() {
            memory.stage_empty_reference(occurrence, destination);
        } else if reference.relation().is_backing_region() {
            memory.stage_unresolved_backing_reference(occurrence, destination);
        } else if let Some(logical) = logical {
            memory.stage_returned_reference(
                occurrence,
                destination,
                logical,
                reference
                    .addressed_type()
                    .expect("independent reference retains its target type"),
                [],
            );
        } else {
            memory.stage_unknown(occurrence, destination);
        }
    }

    fn stage_reference_sources(
        &self,
        memory: &mut crate::analysis::storage_flow::memory::State,
        staged: StagedReference<'_>,
        sources: impl IntoIterator<Item = crate::analysis::storage_flow::memory::Source>,
        pointer_regions: Option<&[Target]>,
    ) {
        let mut sources = sources.into_iter().peekable();

        if sources.peek().is_none() {
            self.stage_unresolved_reference(memory, staged, pointer_regions);

            return;
        }

        for source in sources {
            // Alternatives share the same destination projection.
            self.stage_reference(memory, source, staged.clone());
        }
    }

    fn stage_unresolved_reference(
        &self,
        memory: &mut crate::analysis::storage_flow::memory::State,
        staged: StagedReference<'_>,
        pointer_regions: Option<&[Target]>,
    ) {
        let StagedReference { occurrence, destination, logical, ty, reference } = staged;

        if reference.target_path().is_some_and(|path| {
            matches!(path.steps().last(), Some(bray_bound_tree::StorageReferenceStep::Backing { .. }))
        }) {
            memory.stage_unresolved_backing_reference(occurrence, destination);

            return;
        }

        if let (Some(logical), Some(regions), Some(target)) = (
            logical,
            pointer_regions,
            crate::representation::reference_target_type(self.request, ty),
        ) {
            memory.stage_returned_reference(occurrence, destination, logical.clone(), target, regions.iter().cloned());
        } else {
            memory.stage_unknown(occurrence, destination);
        }
    }

    fn stage_reference(
        &self,
        memory: &mut crate::analysis::storage_flow::memory::State,
        source: crate::analysis::storage_flow::memory::Source,
        staged: StagedReference<'_>,
    ) {
        let StagedReference { occurrence, logical, reference, .. } = staged;

        let relation = reference.relation();
        let values = self.request.semantic_values();

        let reached = if let Some(path) = reference.reads() {
            // The captured source shares its immutable snapshot while route reads use a value.
            match memory.follow_source_reference_reads(values, source.clone(), path) {
                Some(reached) => reached,
                None => {
                    let regions = (reference.target_path().is_none() && reference.addressed_type().is_none())
                        .then(|| memory.pointer_regions_before_last_read(values, source, path))
                        .flatten();

                    self.stage_unresolved_reference(memory, staged, regions.as_deref());

                    return;
                }
            }
        } else {
            vec![source]
        };

        if let Some(path) = reference.target_path() {
            let targets = reached.iter().try_fold(Vec::new(), |mut targets, source| {
                targets.extend(memory.follow_effect_path(values, source.mutation_targets(memory)?, path)?);

                Some(targets)
            });

            let Some(targets) = targets else {
                self.stage_unresolved_reference(memory, staged, None);
                return;
            };

            let bounded = relation.provenance() == bray_symbols::DependencyReferenceProvenance::InputRegions;
            let mut regions = Vec::new();

            for target in targets {
                if !bounded && let Some(address) = target.address {
                    memory.stage_address(occurrence, address, staged.destination.clone(), reference);
                } else {
                    regions.push(target.footprint);
                }
            }

            if !regions.is_empty() {
                let ty = reference
                    .addressed_type()
                    .expect("projected reference retains its reached type");

                memory.stage_reference_regions(occurrence, staged.destination, logical, ty, regions);
            }
        } else if relation.provenance() == bray_symbols::DependencyReferenceProvenance::InputRegions {
            let Some(regions) = reached.iter().map(|source| source.regions(memory)).collect::<Option<Vec<_>>>() else {
                memory.stage_unknown(occurrence, staged.destination);
                return;
            };

            let ty = reference.addressed_type().expect("reference regions retain their output type");

            memory.stage_reference_regions(occurrence, staged.destination, logical, ty, regions.into_iter().flatten());
        } else {
            for source in reached {
                self.stage_reference_value(memory, source, staged.clone());
            }
        }
    }

    fn stage_reference_value(
        &self,
        memory: &mut crate::analysis::storage_flow::memory::State,
        source: crate::analysis::storage_flow::memory::Source,
        staged: StagedReference<'_>,
    ) {
        let StagedReference { occurrence, destination, ty, reference, .. } = staged;

        let relation = reference.relation();

        if reference.exposes_borrow() {
            memory.stage_exposed_borrow(occurrence, source, destination, relation.is_exact());
        } else if reference.addressed_type().is_some() {
            let Source::Value(target) = source else {
                memory.stage_unknown(occurrence, destination);
                return;
            };

            memory.stage_address(occurrence, target, destination.clone(), reference);
        } else if relation.is_exact() {
            source.stage(memory, occurrence, destination);
        } else {
            let borrow = (relation.kind() == bray_symbols::DependencyReferenceKind::Borrow
                && relation.provenance() == bray_symbols::DependencyReferenceProvenance::Alternatives)
                .then(|| crate::representation::borrow_target_type(self.request.semantic_values(), ty))
                .flatten();

            memory.stage_forwarded_reference(occurrence, destination, &source, borrow);
        }
    }
}
