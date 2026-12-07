use bray_bound_tree::{BoundExecutionSite, StorageReferencePath};
use bray_symbols::{
    CapturedValueOutcome, DependencyStoredValue, DependencyStoredValuePath, DependencySubject, DependencySubjectRoot,
};

use super::super::super::core::StorageFlowCollector;
use super::staging::InvocationOutputs;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Place, Source, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(super) fn output_logical_path(
        &self,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        subject: &DependencySubject,
        route: &StorageReferencePath,
    ) -> Option<Place> {
        match invocation {
            InvocationOutputs::Call { .. } => self.invocation_logical_path(occurrence, subject),
            InvocationOutputs::Lifecycle { path, .. } if subject.subject_root() == DependencySubjectRoot::Receiver => {
                let path = (*path)?;

                Some(Place {
                    root: path.root,
                    projections: path.projections.iter().chain(route.projections()).copied().collect(),
                })
            }
            InvocationOutputs::Lifecycle { .. } => None,
            InvocationOutputs::Frame { result, .. } if subject.subject_root() == DependencySubjectRoot::Result => {
                let result = (*result)?;

                Some(Place {
                    root: result.root,
                    projections: result.projections.iter().chain(route.projections()).copied().collect(),
                })
            }
            InvocationOutputs::Frame { .. } => None,
        }
    }

    pub(super) fn output_locations(
        &self,
        state: &StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        subject: &DependencySubject,
        path: &StorageReferencePath,
        output: bool,
    ) -> Option<Vec<Target>> {
        match invocation {
            InvocationOutputs::Call { entry, .. } => {
                let root = subject.subject_root();

                if root.is_static() || root == DependencySubjectRoot::Result {
                    return self.invocation_stored_locations(state, occurrence, subject, path, output);
                }

                let captured = self.execution.invocation_capture((*entry)?, occurrence, root)?;
                let path = self.invocation_reference_path(occurrence, root, path)?;

                state
                    .memory
                    .captured_dependency_targets(self.request.semantic_values(), captured, &path)
                    .map(|(targets, _)| targets)
            }
            InvocationOutputs::Lifecycle { receiver, .. } => {
                self.cleanup_subject_locations(&state.memory, *receiver, subject, Some(path))
            }
            InvocationOutputs::Frame { entry, has_receiver, result, .. } => {
                let root = subject.subject_root();
                let values = self.request.semantic_values();

                if root == DependencySubjectRoot::Result && output {
                    let result = Target::storage((*result)?.clone());

                    return state
                        .memory
                        .staged_reference_locations(occurrence, values, &result, &result, path);
                }

                if root.is_static() {
                    let start = self.static_location(&DependencySubject::root(root))?;

                    return state.memory.reference_locations(values, start, path, None);
                }

                let captured = entry.argument_storage(root.input_ordinal(*has_receiver)?)?;
                let sources = state.memory.captured_reference_sources(values, captured, path)?;

                sources
                    .into_iter()
                    .map(|source| match source {
                        Source::Value(location) => Some(location),
                        Source::Borrow(_) | Source::Captured(_) => None,
                    })
                    .collect()
            }
        }
    }

    pub(super) fn output_sources(
        &self,
        state: &StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        subject: &DependencySubject,
    ) -> Option<Vec<Source>> {
        match invocation {
            InvocationOutputs::Call { entry, .. } => {
                self.admitted_reference_sources(state, occurrence, *entry, subject)
            }
            InvocationOutputs::Lifecycle { .. } => {
                let (_, path) = invocation.storage().subject(subject)?;

                self.output_locations(state, occurrence, invocation, subject, path, false)
                    .map(|locations| locations.into_iter().map(Source::Value).collect())
            }
            InvocationOutputs::Frame { entry, has_receiver, .. } => {
                let root = subject.subject_root();

                let (_, path) = invocation.storage().subject(subject)?;

                if root.is_static() {
                    return self
                        .output_locations(state, occurrence, invocation, subject, path, false)
                        .map(|locations| locations.into_iter().map(Source::Value).collect());
                }

                let captured = entry.argument_storage(root.input_ordinal(*has_receiver)?)?;

                state
                    .memory
                    .captured_reference_sources(self.request.semantic_values(), captured, path)
            }
        }
    }

    pub(super) fn output_pointer_regions(
        &self,
        state: &StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        subject: &DependencySubject,
    ) -> Option<Vec<Target>> {
        let root = subject.subject_root();

        let (_, path) = invocation.storage().subject(subject)?;

        let (captured, path) = match invocation {
            InvocationOutputs::Call { entry, .. } => (
                self.execution.invocation_capture((*entry)?, occurrence, root)?,
                self.invocation_reference_path(occurrence, root, path)?,
            ),
            InvocationOutputs::Frame { entry, has_receiver, .. } => (
                entry.argument_storage(root.input_ordinal(*has_receiver)?)?,
                std::borrow::Cow::Borrowed(path),
            ),
            InvocationOutputs::Lifecycle { .. } => return None,
        };

        // The route takes a value while the admission retains its immutable capture.
        state.memory.pointer_regions_before_last_read(
            self.request.semantic_values(),
            Source::Captured(captured.clone()),
            &path,
        )
    }

    pub(super) fn output_root(
        &self,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        root: DependencySubjectRoot,
    ) -> Option<Target> {
        match invocation {
            InvocationOutputs::Call { .. } => self.invocation_stored_root(occurrence, root),
            InvocationOutputs::Lifecycle { receiver, .. } if root == DependencySubjectRoot::Receiver => {
                receiver.cloned()
            }
            InvocationOutputs::Lifecycle { .. } => self.static_location(&DependencySubject::root(root)),
            InvocationOutputs::Frame { result, .. } if root == DependencySubjectRoot::Result => {
                Some(Target::storage((*result)?.clone()))
            }
            InvocationOutputs::Frame { .. } => self.static_location(&DependencySubject::root(root)),
        }
    }

    pub(super) fn stage_stored_outputs<'outcome>(
        &self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        outcomes: impl Iterator<Item = &'outcome CapturedValueOutcome>,
    ) {
        let stored = CapturedValueOutcome::stored_dependencies(outcomes, DependencySubject::contains);

        self.stage_stored_values(state, occurrence, invocation, &stored);
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn stage_stored_values(
        &self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        stored: &[DependencyStoredValue],
    ) {
        let transfers = self.stored_transfers(
            stored,
            |endpoint, output| {
                let subject = endpoint.subject();

                let (_, path) = invocation.storage().stored_value_path(endpoint)?;

                let inline_source = !output
                    && endpoint.dereferences() == 0
                    && !path.projections().contains(&bray_bound_tree::StorageProjection::OwnedTarget)
                    && !matches!(invocation, InvocationOutputs::Lifecycle { .. });

                let sources = if inline_source {
                    self.output_sources(state, occurrence, invocation, subject)?
                } else if !output
                    && let InvocationOutputs::Frame { entry, has_receiver, .. } = invocation
                    && let Some(input) = subject.subject_root().input_ordinal(*has_receiver)
                {
                    let captured = entry.argument_storage(input)?;

                    state
                        .memory
                        .captured_reference_sources(self.request.semantic_values(), captured, path)?
                } else {
                    self.output_locations(state, occurrence, invocation, subject, path, output)?
                        .into_iter()
                        .map(Source::Value)
                        .collect()
                };

                Some(sources)
            },
            |endpoint| self.output_root(occurrence, invocation, endpoint.subject().subject_root()),
        );

        for (destination, sources, complete) in transfers {
            state
                .memory
                .stage_whole_sources(occurrence, destination, sources, complete, false);
        }
    }

    fn stored_transfers(
        &self,
        stored: &[DependencyStoredValue],
        resolve: impl Fn(&DependencyStoredValuePath, bool) -> Option<Vec<Source>>,
        containing: impl Fn(&DependencyStoredValuePath) -> Option<Target>,
    ) -> Vec<(Target, Vec<Source>, bool)> {
        let mut transfers = Vec::new();

        for value in stored {
            let Some(destinations) = resolve(value.destination(), true) else {
                if let Some(root) = containing(value.destination()) {
                    transfers.push((root, Vec::new(), false));
                }

                continue;
            };

            let mut sources = Vec::new();
            let mut complete = value.is_complete() && destinations.len() == 1;

            for source in value.sources() {
                match resolve(source, false) {
                    Some(resolved) => {
                        complete &= !resolved.is_empty();
                        sources.extend(resolved);
                    }
                    None => complete = false,
                }
            }

            for destination in destinations {
                let Source::Value(destination) = destination else {
                    panic!("stored output endpoint must resolve to a value location");
                };

                // Alternative outputs share captured source identities, never mutable value state.
                transfers.push((destination, sources.clone(), complete));
            }
        }

        transfers
    }
}
