use std::collections::{BTreeMap, BTreeSet};

use super::model::ExecutionState;
use super::witnesses::observes_address_data;
use crate::ExecutionCondition;

impl ExecutionState {
    /// The admitted invocation shared with the physical transition producer.
    pub(in crate::analysis) fn admitted_receiver(
        &self,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) -> ExecutionCondition {
        self.entries
            .get(&invocation)
            .and_then(|entry| {
                crate::ValueName::argument(bray_symbols::SymbolOrdinal::new(0)).value_in(&entry.arguments)
            })
            .unwrap_or_else(ExecutionCondition::unknown)
    }

    pub(in crate::analysis) fn admitted_call(
        &self,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) -> Option<&crate::ExecutionCallEvidence> {
        self.entries.get(&invocation).map(std::sync::Arc::as_ref)
    }

    pub(in crate::analysis::guarantee) fn admitted_call_mut(
        &mut self,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) -> Option<&mut crate::ExecutionCallEvidence> {
        self.entries.get_mut(&invocation).map(std::sync::Arc::make_mut)
    }

    pub(in crate::analysis::guarantee) fn extracted_input_snapshots(
        &self,
        mutation: bray_bound_tree::StorageMutation,
        frame: Option<&crate::ExecutionCallEvidence>,
    ) -> crate::execution_guarantees::RetainedSnapshots {
        self.admitted_call(mutation.occurrence())
            .into_iter()
            .chain(frame)
            .flat_map(|entry| entry.extracted_values.values().cloned())
            .collect()
    }

    pub(in crate::analysis::guarantee) fn admitted_extraction(
        &self,
        invocation: bray_bound_tree::BoundExecutionSite,
        producer: Option<&bray_bound_tree::StorageDeferredProducer>,
        term: bray_symbols::ConstantTermId,
    ) -> Option<&ExecutionCondition> {
        let entry = self.admitted_call(invocation)?;

        let entry = if let Some(producer) = producer {
            let frame = entry
                .arguments
                .get(&crate::ValueName::argument(bray_symbols::SymbolOrdinal::new(0)))?
                .deferred_value()?;

            &frame.producers.get(producer)?.entry
        } else {
            entry
        };

        entry.extracted_values.get(&term)
    }

    /// Admission reads the current referent of the retained frame descriptor.
    pub(in crate::analysis::guarantee) fn capture_frame_extractions(
        &self,
        entry: &mut crate::ExecutionCallEvidence,
        values: BTreeMap<bray_symbols::ConstantTermId, ExecutionCondition>,
    ) {
        if !entry.extracted_values.is_empty() {
            let owned = self.witness_snapshots(entry.owned_arguments());

            entry.witness_inputs.retain(|owner, _| owned.retains_owner(owner));

            entry
                .witness_allocations
                .retain(|_, owner| entry.witness_inputs.contains_key(owner));
        }

        entry.extracted_values = values;

        let reached = entry.extracted_values.values().cloned();

        let witnesses = self
            .owned_witnesses(reached.clone())
            .filter(|(_, witness)| witness.available)
            .map(|(owner, witness)| (owner.clone(), std::sync::Arc::clone(witness)))
            .collect::<BTreeMap<_, _>>();

        entry.witness_allocations.extend(
            self.allocation_owners
                .iter()
                .filter(|(_, owner)| witnesses.contains_key(owner))
                .map(|(condition, owner)| (condition.clone(), owner.clone())),
        );

        entry.witness_inputs.extend(witnesses);

        entry
            .trusted_assumptions
            .extend(self.call_trusted_assumptions(reached).iter().cloned());
    }

    pub(in crate::analysis::guarantee) fn suspend_admitted_witnesses(
        &mut self,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) {
        let Some(entry) = self.entries.get(&invocation).filter(|entry| !entry.witness_inputs.is_empty()) else {
            return;
        };

        let carriers = entry.witness_inputs.keys().cloned().collect();

        self.suspend_owned_witnesses(&carriers);
    }

    pub(in crate::analysis::guarantee) fn admitted_private_witnesses(
        &self,
        invocation: Option<bray_bound_tree::BoundExecutionSite>,
    ) -> Vec<std::sync::Arc<crate::execution_guarantees::ExecutionWitness>> {
        let Some(invocation) =
            invocation.filter(|invocation| self.entries.get(invocation).is_some_and(|entry| !entry.pending_execution))
        else {
            return Vec::new();
        };

        let entry = &self.entries[&invocation];
        let proof = self.ordinary_proof();
        let mut witnesses = entry.witness_inputs.values().cloned().collect::<Vec<_>>();
        let mut seen = std::collections::HashSet::new();

        for value in entry.witness_sources().flat_map(|value| self.witness_values(&value)) {
            if !matches!(
                value.ownership_identity(),
                Some((crate::execution_guarantees::ExecutionObservationKind::Owned, _))
            ) {
                continue;
            }

            if let Some(frame) = value.deferred_value()
                && seen.insert(std::sync::Arc::as_ptr(frame))
            {
                witnesses.extend(
                    frame
                        .producers
                        .values()
                        .filter(|candidate| super::super::deferred::possible(&candidate.selection, &proof))
                        .flat_map(|candidate| candidate.entry.witness_inputs.values().cloned()),
                );
            }
        }

        witnesses
    }

    /// Carries admitted proof into a nested frame only through its complete owned captures.
    pub(in crate::analysis::guarantee) fn transfer_frame_admission(
        &self,
        parent: &crate::ExecutionCallEvidence,
        child: &mut crate::ExecutionCallEvidence,
    ) {
        child.borrow_owners = child
            .positional_arguments()
            .filter_map(|(ordinal, argument)| {
                if !argument.is_reference() {
                    return None;
                }

                let mut inherited = parent.positional_arguments().filter_map(|(source, captured)| {
                    std::ptr::eq(argument.kind(), captured.kind())
                        .then(|| parent.borrow_owners.get(&source))
                        .flatten()
                });

                let first = inherited.next()?;

                let owners = if let Some(second) = inherited.next() {
                    bray_base::sorted_unique_shared_slice(
                        [first, second]
                            .into_iter()
                            .chain(inherited)
                            .flat_map(|owners| owners.iter().cloned()),
                    )
                } else {
                    std::sync::Arc::clone(first)
                };

                Some((ordinal, owners))
            })
            .collect();

        if !parent.addresses.is_empty() {
            child.addresses = child
                .positional_arguments()
                .filter_map(|(ordinal, argument)| {
                    let observed = self.reached_address_data(argument);
                    let mut bounds = crate::execution_guarantees::AddressDependencies::new();

                    for (address, places) in parent.addresses.values().flatten() {
                        if observes_address_data(&observed, address) {
                            bounds.entry(address.clone()).or_default().extend(places.iter().cloned());
                        }
                    }

                    (!bounds.is_empty()).then(|| (crate::ValueName::argument(ordinal), bounds))
                })
                .collect();
        }

        let owners = self.witness_snapshots(child.owned_arguments());

        child.witness_inputs = parent
            .witness_inputs
            .iter()
            .filter(|(owner, _)| owners.retains_owner(owner))
            .map(|(owner, witness)| (owner.clone(), std::sync::Arc::clone(witness)))
            .collect();

        child.witness_allocations = parent
            .witness_allocations
            .iter()
            .filter(|(_, owner)| child.witness_inputs.contains_key(*owner))
            .map(|(condition, owner)| (condition.clone(), owner.clone()))
            .collect();

        child.trusted_assumptions = private_admission_facts(parent, child.witness_inputs.values(), &self.proofs).into();
    }
}

/// Retain proved admission from the same private complete carriers, without publishing it.
pub(super) fn stable_private_frame_witnesses(
    stable: &crate::execution_guarantees::ObservationSet,
    owners: &crate::execution_guarantees::RetainedSnapshots,
) -> std::collections::HashSet<*const crate::execution_guarantees::ExecutionWitness> {
    let mut retained = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();

    for frame in owners
        .owned_deferred_frames()
        .filter(|frame| seen.insert(std::sync::Arc::as_ptr(frame)))
    {
        for candidate in frame.producers.values() {
            let entry = &candidate.entry;

            if !entry.pending_execution || entry.witness_inputs.is_empty() {
                continue;
            }

            // Retained inactive frames keep their actual owned captures. A capture
            // with reachable storage still needs the operation's checked frame.
            let private = entry
                .owned_arguments()
                .filter(|value| {
                    !value.is_reference()
                        && value.inline_captured_storage().is_some_and(|capture| {
                            use bray_bound_tree::StorageObservationKind::{Marker, Mutable};

                            capture.observations().any(|(_, kind)| kind.is_immutable_inline())
                                && capture.observations().all(|(path, kind)| {
                                    kind.is_ordinary_inline()
                                        || kind == Mutable
                                            && capture
                                                .observations()
                                                .any(|(other, kind)| path == other && matches!(kind, Marker(_)))
                                })
                                && capture.complete_carried_regions().is_some_and(|regions| regions.is_empty())
                        })
                })
                .collect::<crate::execution_guarantees::RetainedSnapshots>();

            for (owner, witness) in &entry.witness_inputs {
                if private.retains_owner(owner)
                    && witness.dependencies.is_empty()
                    && !witness.conditions.is_empty()
                    && witness.conditions.iter().all(|(condition, support)| {
                        support.addresses.is_empty()
                            && condition
                                .observes_only(|value| private.retains_contents(value) || stable.preserves(value))
                    })
                {
                    retained.insert(std::sync::Arc::as_ptr(witness));
                }
            }
        }
    }

    retained
}

pub(super) fn private_admission_facts<'a>(
    entry: &crate::ExecutionCallEvidence,
    private: impl IntoIterator<Item = &'a std::sync::Arc<crate::execution_guarantees::ExecutionWitness>>,
    proofs: &crate::execution_guarantees::ExecutionProofCache,
) -> BTreeSet<(ExecutionCondition, bool)> {
    let mut retained = BTreeSet::new();

    for witness in private {
        for condition in witness.owning_conditions(proofs.proof(&entry.trusted_assumptions, &entry.assumptions)) {
            condition.clone().assume(true, &mut retained);
        }
    }

    retained
}
