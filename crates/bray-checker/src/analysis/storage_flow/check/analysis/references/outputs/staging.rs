use bray_bound_tree::{
    BoundCallDependencyContracts, BoundCallReference, BoundCallStorage, BoundExecutionSite, StorageObservedTarget,
};
use bray_symbols::{CapturedValueOutcome, DependencySubject, DependencySubjectRoot};
use std::collections::BTreeMap;

use super::super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Place, Source, Target};
use crate::analysis::storage_flow::model::StorageFlowState;
use crate::storage::storage_projections;

pub(in crate::analysis::storage_flow::check::analysis) enum InvocationOutputs<'a> {
    Call {
        contracts: &'a BoundCallDependencyContracts,
        entry: Option<&'a crate::ExecutionCallEvidence>,
        roots: &'a [Target],
    },
    Lifecycle {
        storage: &'a BoundCallStorage,
        receiver: Option<&'a Target>,
        path: Option<&'a Place>,
    },
    Frame {
        storage: &'a BoundCallStorage,
        entry: &'a crate::ExecutionCallEvidence,
        has_receiver: bool,
        result: Option<&'a Place>,
    },
}

impl InvocationOutputs<'_> {
    pub(in crate::analysis::storage_flow::check::analysis) fn storage(&self) -> &BoundCallStorage {
        match self {
            Self::Call { contracts, .. } => contracts.storage(),
            Self::Lifecycle { storage, .. } | Self::Frame { storage, .. } => storage,
        }
    }
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn stage_invocation_outputs<'outcome>(
        &self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: InvocationOutputs<'_>,
        references: &mut [BoundCallReference],
        outcomes: impl Iterator<Item = &'outcome CapturedValueOutcome> + Clone,
        mut returned_referents: Option<&mut BTreeMap<Place, StorageObservedTarget>>,
    ) {
        state.memory.begin_transition(occurrence);

        if matches!(invocation, InvocationOutputs::Lifecycle { receiver: None, .. }) {
            return;
        }

        let inactive = self.inactive_output_paths(occurrence, &invocation, outcomes.clone());

        for payload in &inactive {
            state
                .memory
                .stage_no_payload_alternative(occurrence, Target::storage(payload.clone()));
        }

        self.stage_owned_result(state, occurrence, &invocation, &inactive, outcomes.clone());

        // Allocation anchors must be available before binding their payload routes.
        references.sort_by_key(|reference| {
            let relation = reference.relation();

            let depth = invocation
                .storage()
                .subject(relation.exit())
                .map_or(0, |(_, path)| path.steps().len());

            (depth, relation.entry().is_some())
        });

        for reference in references {
            self.stage_invocation_reference(
                state,
                occurrence,
                &invocation,
                reference,
                returned_referents.as_deref_mut(),
            );
        }

        match &invocation {
            InvocationOutputs::Call { roots, .. } => {
                if let Some(result) = self.invocation_result(occurrence) {
                    self.stage_result_reference_bounds(state, occurrence, &result, &inactive, |_, _| {
                        roots.iter().cloned()
                    });
                }
            }
            InvocationOutputs::Frame { result, entry, .. } => {
                let result = result.expect("normal frame output retains its result destination");

                self.stage_result_reference_bounds(state, occurrence, result, &inactive, |memory, _| {
                    self.invocation_roots(memory, Some(entry)).regions().to_vec()
                });
            }
            InvocationOutputs::Lifecycle { .. } => {}
        }

        self.stage_stored_outputs(state, occurrence, &invocation, outcomes);
    }

    /// An inline conversion publishes its evaluated operand independently of a callee contract.
    pub(in crate::analysis::storage_flow::check::analysis) fn stage_inline_input(
        &self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        entry: Option<&crate::ExecutionCallEvidence>,
    ) -> bool {
        let BoundExecutionSite::CallInput { expression, ordinal } = occurrence else {
            return false;
        };

        let Some(selection) = self.execution.semantics.selections().expression(expression) else {
            return false;
        };

        let input = selection.input(ordinal).expect("input materialization retains its selection");

        let Some(projections) = input.inline_materialization_path() else {
            return false;
        };

        state.memory.begin_transition(occurrence);

        let source = entry.and_then(|entry| entry.argument_storage(bray_symbols::SymbolOrdinal::new(0)));

        if let Some(source) = source {
            let destination = self
                .invocation_result(occurrence)
                .expect("inline materialization retains its input slot");

            Source::Captured(source.clone()).stage(
                &mut state.memory,
                occurrence,
                Target::storage(destination).project(projections),
            );
        }

        true
    }

    fn inactive_output_paths<'outcome>(
        &self,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        outcomes: impl Iterator<Item = &'outcome CapturedValueOutcome>,
    ) -> Vec<Place> {
        let inactive = CapturedValueOutcome::common_inactive_payloads(outcomes, DependencySubject::contains);

        inactive
            .iter()
            .filter(|subject| subject.subject_root() == DependencySubjectRoot::Result)
            .filter_map(|subject| match invocation {
                InvocationOutputs::Call { .. } => self.invocation_logical_path(occurrence, subject),
                InvocationOutputs::Frame { result, .. } => {
                    let result = (*result)?;
                    let projections = storage_projections(self.request.semantic_values(), subject.projections())?;

                    Some(Place {
                        root: result.root,
                        projections: result.projections.iter().chain(&projections).copied().collect(),
                    })
                }
                InvocationOutputs::Lifecycle { .. } => None,
            })
            .collect()
    }

    fn stage_owned_result<'outcome>(
        &self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        inactive: &[Place],
        outcomes: impl Iterator<Item = &'outcome CapturedValueOutcome>,
    ) {
        let destination = match invocation {
            InvocationOutputs::Call { .. } => self.invocation_result(occurrence),
            InvocationOutputs::Frame { result, .. } => (*result).cloned(),
            InvocationOutputs::Lifecycle { .. } => None,
        };

        let Some(destination) = destination else {
            return;
        };

        let transfers = bray_symbols::DependencyOwnedResult::common_transfers(outcomes.map(|row| &row.ownership), &[]);

        self.stage_returned_values(state, occurrence, invocation, &destination, transfers);
        self.stage_result_backings(state, occurrence, invocation, &destination, inactive);
    }

    fn stage_result_backings(
        &self,
        state: &mut StorageFlowState,
        occurrence: BoundExecutionSite,
        invocation: &InvocationOutputs<'_>,
        destination: &Place,
        inactive: &[Place],
    ) {
        let values = self.request.semantic_values();
        let root = Target::storage(Place::root(destination.root));

        for (owner, (route, ty)) in self
            .input
            .owned_backings
            .range(destination.clone()..)
            .take_while(|(owner, _)| destination.contains(owner))
        {
            if inactive.iter().any(|absent| absent.contains(owner)) || route.reads().next().is_some() {
                continue;
            }

            let Some(locations) = state.memory.staged_reference_locations(occurrence, values, &root, &root, route)
            else {
                continue;
            };

            let [location] = locations.as_slice() else {
                continue;
            };

            if !location.is_exact() {
                continue;
            }

            // Every storage policy moves the contained value into the box target.
            // Only the compiler-provided heap policy owns a fresh allocation for it.
            let storage = (owner == destination && matches!(invocation, InvocationOutputs::Call { .. }))
                .then(|| self.storage_construction(occurrence))
                .flatten();

            let heap = storage.as_ref().is_some_and(|callable| self.is_heap_construction(callable));

            let source = match invocation {
                InvocationOutputs::Call { entry, .. } if storage.is_some() => {
                    let root = DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0));

                    entry
                        .and_then(|entry| self.execution.invocation_capture(entry, occurrence, root))
                        .cloned()
                        .map(Source::Captured)
                }
                _ => None,
            };

            if let Some(backing) =
                state
                    .memory
                    .stage_owned_backing(occurrence, location.clone(), owner.clone(), Some(*ty), heap)
                && let Some(source) = source
            {
                source.stage(&mut state.memory, occurrence, backing);
            }
        }
    }

    /// Returns the selected `Storage<T>.create` callable of a box construction.
    fn storage_construction(&self, occurrence: BoundExecutionSite) -> Option<bray_symbols::CallableInstanceData> {
        use bray_bound_tree::{ConstructionTarget, SelectedOperation, SemanticSelection};

        let Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) = occurrence
            .expression()
            .and_then(|expression| self.execution.semantics.selections().expression(expression))
        else {
            return None;
        };

        match construction.target() {
            ConstructionTarget::TypeForm { callable, .. } => Some(callable),
            _ => None,
        }
    }

    fn is_heap_construction(&self, callable: &bray_symbols::CallableInstanceData) -> bool {
        use bray_symbols::TraitCallableFulfillmentSymbolId;

        let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("HeapStorageCreate")
            .expect("the compiler-provided heap constructor has a known declaration");

        self.request
            .available_compiler_known_symbols()
            .declaration_symbol::<TraitCallableFulfillmentSymbolId>(&key)
            .is_some_and(|symbol| callable.definition().symbol() == symbol.into())
    }
}
