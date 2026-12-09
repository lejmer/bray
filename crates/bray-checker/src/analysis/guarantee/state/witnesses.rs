use crate::execution_guarantees::{ExecutionAssumptions, ExecutionObservationKind};
use std::collections::BTreeSet;

use super::model::ExecutionState;
use crate::ExecutionCondition;

impl ExecutionState {
    /// Admitted execution takes support out of the public ledger.
    pub(in crate::analysis::guarantee) fn suspend_owned_witnesses(&mut self, carriers: &BTreeSet<ExecutionCondition>) {
        if carriers.is_empty() {
            return;
        }

        let mut retired = BTreeSet::new();

        for carrier in carriers {
            let Some(witness) = self.witnesses.remove(carrier) else {
                continue;
            };

            for condition in witness.conditions.keys() {
                condition.clone().assume(true, &mut retired);
            }
        }

        self.allocation_owners.retain(|_, owner| !carriers.contains(owner));

        self.exclude_live_witnesses(&mut retired);

        if !retired.is_empty() {
            self.trusted_assumptions.retain(|fact| !retired.contains(fact));
        }
    }

    /// Takes each carrier's support out of the public ledger where its selection holds.
    /// Elsewhere the carrier keeps its claims.
    pub(in crate::analysis::guarantee) fn suspend_selected_witnesses(
        &mut self,
        selected: Vec<(ExecutionCondition, ExecutionCondition)>,
    ) {
        if selected.is_empty() {
            return;
        }

        let mut retired = BTreeSet::new();
        let mut guarded = BTreeSet::new();

        for (carrier, selection) in selected {
            let Some(witness) = self.witnesses.get(&carrier) else {
                continue;
            };

            let unless_selected = |condition: &ExecutionCondition| {
                ExecutionCondition::operation(
                    bray_bound_tree::BoundOperator::LogicalOr,
                    vec![selection.clone(), condition.clone()],
                )
            };

            for condition in witness.conditions.keys() {
                condition.clone().assume(true, &mut retired);
                unless_selected(condition).assume(true, &mut guarded);
            }

            let witness = witness
                .try_map_conditions(|condition| Ok::<_, std::convert::Infallible>(unless_selected(condition)))
                .unwrap_or_else(|never| match never {});

            self.witnesses.insert(carrier, witness);
        }

        self.exclude_live_witnesses(&mut retired);

        self.trusted_assumptions.retain(|fact| !retired.contains(fact));
        self.trusted_assumptions.extend(guarded);
    }

    pub(in crate::analysis::guarantee) fn resume_owned_witnesses(
        &mut self,
        entry: &crate::ExecutionCallEvidence,
        returned: &crate::execution_guarantees::RetainedSnapshots,
    ) {
        if entry.witness_inputs.is_empty() || returned.is_empty() {
            return;
        }

        let assumptions = entry.assumptions.joined_with(&self.assumptions);
        let proof = self.proofs.proof(&entry.trusted_assumptions, &assumptions);
        let mut resumed_owners = BTreeSet::new();

        for (owner, witness) in &entry.witness_inputs {
            if !returned.retains_owner(owner) {
                continue;
            }

            let mut resumed = false;

            for condition in witness.conditions.keys() {
                if proof.decide(condition) == Some(true) {
                    resumed = true;

                    condition.clone().assume(true, &mut self.trusted_assumptions);
                }
            }

            if resumed {
                resumed_owners.insert(owner);

                let active = self
                    .witnesses
                    .entry(owner.clone())
                    .or_insert_with(|| std::sync::Arc::clone(witness));

                if !std::sync::Arc::ptr_eq(active, witness) {
                    active.merge(witness);
                }

                if !active.available {
                    std::sync::Arc::make_mut(active).available = true;
                }
            }
        }

        for (condition, owner) in &entry.witness_allocations {
            if resumed_owners.contains(owner) && proof.decide(condition) == Some(true) {
                self.allocation_owners.insert(condition.clone(), owner.clone());
            }
        }
    }

    /// Visits initialized owned components and the checked captures of pending futures.
    pub(in crate::analysis::guarantee) fn owned_values<'a>(
        &'a self,
        value: &ExecutionCondition,
    ) -> impl Iterator<Item = ExecutionCondition> + 'a + use<'a> {
        self.value_contexts(value, false)
    }

    /// A future retains extraction evidence through its loan without owning the pointee.
    pub(in crate::analysis::guarantee) fn witness_values<'a>(
        &'a self,
        value: &ExecutionCondition,
    ) -> impl Iterator<Item = ExecutionCondition> + 'a + use<'a> {
        self.value_contexts(value, true)
    }

    fn value_contexts<'a>(
        &'a self,
        value: &ExecutionCondition,
        extraction_evidence: bool,
    ) -> impl Iterator<Item = ExecutionCondition> + 'a + use<'a> {
        // Snapshots share immutable components. Only the traversal's small worklist is owned.
        let mut pending = vec![value.clone()];

        let mut deferred = BTreeSet::new();

        std::iter::from_fn(move || {
            let value = pending.pop()?;

            pending.extend(value.owned_components().cloned());

            if extraction_evidence
                && let Some((crate::execution_guarantees::ExecutionObservationKind::Owned, owner)) =
                    value.ownership_identity()
                && let Some(entries) = value.deferred_value()
            {
                for (invocation, candidate) in &entries.producers {
                    if deferred.insert((owner.clone(), invocation.clone())) {
                        pending.extend(candidate.entry.extracted_values.values().cloned());
                    }
                }
            }

            Some(value)
        })
    }

    /// Finds actual witness carriers retained by values and their captured proof sources.
    pub(in crate::analysis::guarantee) fn owned_witnesses(
        &self,
        values: impl IntoIterator<Item = ExecutionCondition>,
    ) -> impl Iterator<
        Item = (
            &ExecutionCondition,
            &std::sync::Arc<crate::execution_guarantees::ExecutionWitness>,
        ),
    > {
        let owned = if self.witnesses.is_empty() {
            crate::execution_guarantees::RetainedSnapshots::default()
        } else {
            self.witness_snapshots(values)
        };

        let count = if owned.is_empty() {
            0
        } else {
            self.witnesses.len()
        };

        self.witnesses
            .iter()
            .take(count)
            .filter(move |(carrier, _)| owned.retains_owner(carrier))
    }

    pub(in crate::analysis::guarantee) fn witness_snapshots(
        &self,
        values: impl IntoIterator<Item = ExecutionCondition>,
    ) -> crate::execution_guarantees::RetainedSnapshots {
        values.into_iter().flat_map(|value| self.witness_values(&value)).collect()
    }

    pub(in crate::analysis::guarantee) fn call_trusted_assumptions(
        &self,
        transferred: impl IntoIterator<Item = ExecutionCondition>,
    ) -> ExecutionAssumptions {
        let mut transferred = transferred.into_iter().collect::<Vec<_>>();
        let mut owners = BTreeSet::new();

        while let Some(value) = transferred.pop() {
            match value.ownership_identity() {
                Some((ExecutionObservationKind::Owned, owner)) => {
                    owners.insert(owner.clone());
                }
                Some((ExecutionObservationKind::Reference, _)) => continue,
                _ => {}
            }

            transferred.extend(value.owned_components().cloned());
        }

        self.trusted_assumptions
            .iter()
            .filter(|(condition, _)| {
                let mut pending = vec![condition];

                while let Some(condition) = pending.pop() {
                    if let Some(owner) = self.allocation_owners.get(condition)
                        && !owners.contains(owner)
                    {
                        return false;
                    }

                    match condition.kind() {
                        crate::ExecutionConditionKind::Trusted(condition) => pending.push(condition),
                        crate::ExecutionConditionKind::Operation(_, operands) => pending.extend(operands.iter()),
                        _ => {}
                    }
                }

                true
            })
            .cloned()
            .collect()
    }

    /// An admitted contract can establish ordinary facts alongside trusted authority.
    pub(in crate::analysis::guarantee) fn assume_contract_condition(&mut self, condition: ExecutionCondition) {
        condition.assume_proof(true, false, &mut |condition, holds| {
            if condition.contains_trusted() {
                // The size limit also bounds the counts and sizes that trusted evidence mentions. A bound holds wherever
                // its evidence does, so proofs use it, but it is no premise and no outcome guard needs it.
                if holds {
                    for bound in self.proofs.types().size_bounds(&condition) {
                        self.assumptions.insert_bound(bound);
                    }
                }

                // The ordinary parts still constrain values. Forgetting the trusted parts keeps what they imply.
                let ordinary =
                    condition.boolean_consequence(holds, &mut |atom| (!atom.contains_trusted()).then(|| atom.clone()));

                if !matches!(
                    ordinary.kind(),
                    crate::ExecutionConditionKind::Boolean(_) | crate::ExecutionConditionKind::Unknown
                ) {
                    ordinary.assume(true, &mut self.assumptions);
                }

                condition.assume(holds, &mut self.trusted_assumptions);
            } else {
                self.assumptions.insert((condition, holds));
            }
        });
    }

    pub(in crate::analysis::guarantee) fn carry_guarantee(
        &mut self,
        carrier: ExecutionCondition,
        condition: ExecutionCondition,
    ) {
        let witness = self.witnesses.entry(carrier.owner_identity().clone()).or_default();

        witness.carry(&condition, true, &Default::default());
    }

    /// Snapshot access bounds independently of the owning carrier's later consumption.
    pub(in crate::analysis::guarantee) fn address_dependencies(
        &self,
        value: &ExecutionCondition,
    ) -> crate::execution_guarantees::AddressDependencies {
        let mut addresses = crate::execution_guarantees::AddressDependencies::new();
        let observed = std::cell::OnceCell::new();
        let proof = self.proof();

        for witness in self.witnesses.values() {
            for (condition, guarantee) in &witness.conditions {
                let mut established = None;

                for (address, owners) in &guarantee.addresses {
                    let observed = observed.get_or_init(|| self.reached_address_data(value));

                    if !observes_address_data(observed, address) {
                        continue;
                    }

                    // Certify the actual observed clause once, after finding an address it supports.
                    if !*established.get_or_insert_with(|| proof.decide(condition) == Some(true)) {
                        break;
                    }

                    addresses.entry(address.clone()).or_default().extend(owners.iter().cloned());
                }
            }
        }

        addresses
    }

    pub(super) fn reached_address_data(&self, value: &ExecutionCondition) -> BTreeSet<ExecutionCondition> {
        let mut pending = self.owned_values(value).collect::<Vec<_>>();
        let mut observed = BTreeSet::new();

        while let Some(value) = pending.pop() {
            // A loan observes its current data without owning its contents.
            let data = value.computed_value();

            if observed.insert(data.clone()) {
                pending.extend(data.owned_components().cloned());
            }
        }

        observed
    }

    pub(in crate::analysis::guarantee) fn directly_carries_witness(&self, value: &ExecutionCondition) -> bool {
        let Some((crate::execution_guarantees::ExecutionObservationKind::Owned, identity)) = value.ownership_identity()
        else {
            return false;
        };

        self.witnesses
            .get(identity)
            .is_some_and(|witness| witness.available && witness.owning_conditions(self.proof()).next().is_some())
    }

    pub(in crate::analysis::guarantee) fn owns_witness(&self, value: &ExecutionCondition) -> bool {
        self.owned_witnesses([value.clone()])
            .any(|(carrier, _)| self.directly_carries_witness(carrier))
    }
}

pub(in crate::analysis::guarantee) fn observes_carried_referent(
    condition: &ExecutionCondition,
    referent: &ExecutionCondition,
) -> bool {
    let mut trusted = condition
        .observations()
        .filter(|value| matches!(value.kind(), crate::ExecutionConditionKind::Trusted(_)))
        .peekable();

    trusted.peek().is_some()
        && trusted.all(|clause| clause.observes_live_where(|value| value.is_owned_projection_of(referent), |_| false))
}

pub(super) fn observes_address_data(observed: &BTreeSet<ExecutionCondition>, address: &ExecutionCondition) -> bool {
    let Some((root, path)) = address.observation_path() else {
        return false;
    };

    observed.iter().any(|data| {
        let Some((source, prefix)) = data.observation_path() else {
            return false;
        };

        if source != root || !path.starts_with(&prefix) {
            return false;
        }

        let actual = path[prefix.len()..]
            .iter()
            .fold(data.clone(), |value, field| value.project(*field))
            .into_referent();

        actual.descriptor_identity().observation_path() == Some((root.clone(), path.clone()))
    })
}
