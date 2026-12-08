use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundCallReference, BoundExecutionSite};

use super::super::flow::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use super::observations::GuaranteeSource;
use crate::{
    CheckerRequestContext, ExecutionCallEvidence, ExecutionCondition, ExecutionPlace, TrustedAddressSubject,
    TrustedCallContract, ValueName,
};

/// A completed trusted call: its sites, contract, entry evidence and storage completion.
pub(super) struct TrustedCall<'call> {
    pub(super) invocation: BoundExecutionSite,
    pub(super) publication: BoundExecutionSite,
    pub(super) output: Option<&'call ExecutionPlace>,
    pub(super) contract: &'call TrustedCallContract,
    pub(super) entry: &'call ExecutionCallEvidence,
    pub(super) observations: &'call bray_bound_tree::StorageCompletion,
}

/// What places the guarantees of a completed trusted call on their carriers and owners.
pub(super) struct GuaranteePublication<'call> {
    pub(super) call: &'call TrustedCall<'call>,
    /// References that the call's admitted outputs establish.
    pub(super) references: &'call [BoundCallReference],
    pub(super) guarantees: &'call CompletionGuarantees<'call>,
    /// The sources of each input's guarantees, by input site.
    pub(super) owners: &'call BTreeMap<BoundExecutionSite, GuaranteeSource>,
    /// Binds a contract condition to the completed call's values.
    pub(super) instantiate: &'call dyn Fn(&ExecutionCondition) -> ExecutionCondition,
}

/// The completed inputs that decide which values carry an input witness.
pub(super) struct WitnessInputs<'call> {
    pub(super) entry: &'call ExecutionCallEvidence,
    pub(super) arguments: &'call BTreeMap<ValueName, ExecutionCondition>,
    pub(super) addresses: &'call [TrustedAddressSubject],
    /// Owners that directly retain an input observation.
    pub(super) direct_owners: &'call BTreeMap<ValueName, ExecutionCondition>,
}

#[derive(Default)]
pub(super) struct CompletionGuarantees<'contract> {
    conditions: Vec<ExecutionCondition>,
    subjects: Vec<(ExecutionCondition, &'contract ExecutionCondition)>,
    pub(super) addresses: Vec<TrustedAddressSubject>,
}

impl<'contract> CompletionGuarantees<'contract> {
    pub(super) fn prepare(contract: &'contract TrustedCallContract, entry: &ExecutionCallEvidence) -> (Self, Self) {
        let mut row = Self::default();
        let mut published = Self::default();

        let publication = |condition: &ExecutionCondition| {
            condition.contains_trusted()
                && condition.observes_completion_result()
                && !contract.address_subjects.iter().any(|subject| &subject.condition == condition)
        };

        for condition in contract.guarantees.iter().flat_map(ExecutionCondition::conjuncts) {
            let captured = entry.capture_condition(condition);

            if publication(condition) {
                published.conditions.push(captured);
            } else {
                row.conditions.push(captured);
            }
        }

        for crate::TrustedWitnessSubject { condition, subject } in &contract.witness_subjects {
            let captured = entry.capture_condition(condition);

            if !captured.contains_trusted() {
                continue;
            }

            if publication(condition) {
                published.subjects.push((captured, subject));
            } else {
                row.subjects.push((captured, subject));
            }
        }

        row.addresses
            .extend(contract.address_subjects.iter().map(|address| TrustedAddressSubject {
                condition: entry.capture_condition(&address.condition),
                ..address.clone()
            }));

        (row, published)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.conditions.is_empty() && self.subjects.is_empty() && self.addresses.is_empty()
    }

    pub(super) fn witness_subjects(&self) -> impl Iterator<Item = &ExecutionCondition> {
        self.subjects.iter().map(|(_, subject)| *subject)
    }
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(super) fn publish_call_guarantees(
        &self,
        state: &mut ExecutionState,
        publication: &GuaranteePublication<'_>,
        result: &ExecutionCondition,
        arguments: &BTreeMap<ValueName, ExecutionCondition>,
        direct_owners: &BTreeMap<ValueName, ExecutionCondition>,
        supported: &BTreeSet<ExecutionCondition>,
    ) {
        let guarantees = publication.guarantees;
        let instantiate = publication.instantiate;

        let witness_inputs = WitnessInputs {
            entry: publication.call.entry,
            arguments,
            addresses: &guarantees.addresses,
            direct_owners,
        };

        let carry_result = |state: &mut ExecutionState,
                            template: &ExecutionCondition,
                            guarantee: &ExecutionCondition,
                            carrier: &ExecutionCondition,
                            owning: bool| {
            let sources = self.result_guarantee_owners(publication, template, owning);

            self.carry_result_guarantee(
                state,
                carrier,
                guarantee,
                !publication.call.contract.transferred_inputs.is_empty(),
                owning,
                sources,
            );
        };

        for (template, subject) in &guarantees.subjects {
            let guarantee = instantiate(template);
            let condition = instantiate(subject);

            if subject.observes_completion_result() && supported.iter().any(|proof| proof.implies(&guarantee)) {
                continue;
            }

            // A guarantee discharged solely by its ordinary guard carries no trusted authority.
            if condition == ExecutionCondition::unknown()
                || guarantee.prove_ordinary(&state.assumptions, Some(&state.proofs)) == Some(true)
            {
                continue;
            }

            if subject.observes_completion_result() {
                let carrier = self.borrowed_result_carrier(result, subject).unwrap_or(condition);

                carry_result(state, template, &guarantee, &carrier, true);
                continue;
            }

            self.carry_input_witnesses(state, &witness_inputs, (template, subject), (&guarantee, &condition), |_| {
                self.input_guarantee_addresses(publication, template)
            });
        }

        self.carry_input_access_guarantees(publication, state);

        for template in guarantees
            .conditions
            .iter()
            .filter(|guarantee| guarantee.contains_trusted() && guarantee.observes_completion_result())
        {
            if guarantees
                .subjects
                .iter()
                .any(|(guarantee, subject)| guarantee == template && subject.observes_completion_result())
            {
                continue;
            }

            let guarantee = instantiate(template);

            if !supported.iter().any(|proof| proof.implies(&guarantee))
                && guarantee.prove_ordinary(&state.assumptions, Some(&state.proofs)) != Some(true)
            {
                carry_result(state, template, &guarantee, result, false);
            }
        }

        for condition in &guarantees.conditions {
            state.assume_contract_condition(instantiate(condition));
        }
    }

    /// Carries one witness subject's guarantee on the values that retain its input.
    ///
    /// The first pair is a contract witness subject in its formal context. The second
    /// pair is the same guarantee and subject bound to the completed call.
    pub(super) fn carry_input_witnesses(
        &self,
        state: &mut ExecutionState,
        inputs: &WitnessInputs<'_>,
        (template, subject): (&ExecutionCondition, &ExecutionCondition),
        (guarantee, condition): (&ExecutionCondition, &ExecutionCondition),
        addresses: impl FnOnce(&ExecutionState) -> crate::execution_guarantees::AddressDependencies,
    ) {
        let carriers = self.input_witness_owners(state, inputs, template, subject, condition);

        if carriers.is_empty() {
            return;
        }

        let addresses = addresses(state);

        for carrier in carriers {
            state
                .witnesses
                .entry(carrier.owner_identity().clone())
                .or_default()
                .carry(guarantee, true, &addresses);
        }
    }

    pub(super) fn carry_result_guarantee(
        &self,
        state: &mut ExecutionState,
        carrier: &ExecutionCondition,
        guarantee: &ExecutionCondition,
        transferred: bool,
        owning: bool,
        sources: (
            BTreeSet<crate::ExecutionPlace>,
            crate::execution_guarantees::AddressDependencies,
        ),
    ) {
        let (dependencies, addresses) = sources;

        let witness = state.witnesses.entry(carrier.owner_identity().clone()).or_default();

        if !dependencies.is_subset(&witness.dependencies) {
            std::sync::Arc::make_mut(witness).dependencies.extend(dependencies);
        }

        witness.carry(guarantee, owning, &addresses);

        // Copyable raw-address facts do not own allocation authority. Only a complete
        // owning carrier restricts which transferred values may supply that authority.
        if !owning {
            return;
        }

        let mut pending = vec![guarantee];

        while let Some(predicate) = pending.pop() {
            match predicate.kind() {
                crate::ExecutionConditionKind::Trusted(predicate) => pending.push(predicate),
                crate::ExecutionConditionKind::Operation(_, operands) => pending.extend(operands.iter()),
                crate::ExecutionConditionKind::Predicate(symbol, _, _)
                    if Some(*symbol) == self.owned_allocation && (predicate.observes(carrier) || transferred) =>
                {
                    state
                        .allocation_owners
                        .insert(predicate.clone(), carrier.owner_identity().clone());
                }
                _ => {}
            }
        }
    }
}
