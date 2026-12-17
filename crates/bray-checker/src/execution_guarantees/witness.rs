use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{ExecutionCondition, ExecutionPlace};

/// Witnesses keyed by the complete carrier that retains their evidence.
pub(crate) type ExecutionWitnesses = bray_base::PersistentMap<ExecutionCondition, Arc<ExecutionWitness>>;

/// Renames carriers and their clauses as if every renamed witness were merged
/// into an empty map. Witnesses that keep their carrier and clauses stay shared.
pub(crate) fn rename_witnesses(
    witnesses: &mut ExecutionWitnesses,
    rename: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
    rename_identity: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
) {
    let moved = witnesses
        .iter()
        .filter_map(|(carrier, witness)| {
            let renamed_carrier = rename_identity(carrier);

            let renamed = witness
                .try_map_conditions(|condition| Ok::<_, std::convert::Infallible>(rename(condition)))
                .expect("witness substitution is infallible");

            (renamed_carrier != *carrier || carrier.is_unknown() || !Arc::ptr_eq(&renamed, witness))
                .then(|| (carrier.clone(), renamed_carrier, renamed))
        })
        .collect::<Vec<_>>();

    for (carrier, _, _) in &moved {
        witnesses.remove(carrier);
    }

    // Merging is commutative, so retained witnesses can absorb renamed ones in any order.
    for (_, carrier, witness) in moved {
        if carrier.is_unknown() {
            continue;
        }

        if let Some(previous) = witnesses.get_mut(&carrier) {
            previous.merge(&witness);
        } else {
            witnesses.insert(carrier, witness);
        }
    }
}

/// Physical storage required by access conditions on captured addresses.
pub(crate) type AddressDependencies = BTreeMap<ExecutionCondition, BTreeSet<ExecutionPlace>>;

/// One carried clause distinguishes ownership authority from copyable access facts.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ExecutionGuarantee {
    pub(crate) witness: bool,
    pub(crate) addresses: AddressDependencies,
}

impl ExecutionGuarantee {
    fn contains(&self, incoming: &Self) -> bool {
        (!incoming.witness || self.witness)
            && incoming
                .addresses
                .iter()
                .all(|(address, owners)| self.addresses.get(address).is_some_and(|retained| owners.is_subset(retained)))
    }

    pub(crate) fn extend(&mut self, incoming: &Self) {
        self.witness |= incoming.witness;

        for (address, owners) in &incoming.addresses {
            self.addresses
                .entry(address.clone())
                .or_default()
                .extend(owners.iter().cloned());
        }
    }
}

pub(super) type WitnessConditions = BTreeMap<ExecutionCondition, ExecutionGuarantee>;

/// Trusted evidence retained by one complete value identity.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ExecutionWitness {
    /// This run can use the evidence. Pending child execution retains validity separately.
    pub(crate) available: bool,
    /// A clause and the address permissions that bound its validity.
    pub(crate) conditions: WitnessConditions,
    /// Storage and scoped capabilities required by the complete carrier itself.
    pub(crate) dependencies: BTreeSet<ExecutionPlace>,
}

impl Default for ExecutionWitness {
    fn default() -> Self {
        Self {
            available: true,
            conditions: BTreeMap::new(),
            dependencies: BTreeSet::new(),
        }
    }
}

impl ExecutionWitness {
    pub(crate) fn try_map_conditions<E>(
        self: &Arc<Self>,
        mut map: impl FnMut(&ExecutionCondition) -> Result<ExecutionCondition, E>,
    ) -> Result<Arc<Self>, E> {
        let mut unchanged = true;

        for (condition, guarantee) in &self.conditions {
            unchanged &= map(condition)? == *condition;

            for address in guarantee.addresses.keys() {
                unchanged &= map(address)? == *address;
            }
        }

        // Mapping is pure, so a witness whose conditions all map to themselves is unchanged.
        if unchanged {
            return Ok(Arc::clone(self));
        }

        let mut conditions = WitnessConditions::new();

        for (condition, guarantee) in &self.conditions {
            let condition = map(condition)?;

            if condition == ExecutionCondition::unknown() {
                continue;
            }

            let retained = conditions.entry(condition).or_default();

            retained.witness |= guarantee.witness;

            for (address, owners) in &guarantee.addresses {
                let address = map(address)?;

                if address != ExecutionCondition::unknown() {
                    retained.addresses.entry(address).or_default().extend(owners.iter().cloned());
                }
            }
        }

        Ok(if conditions == self.conditions {
            Arc::clone(self)
        } else {
            Arc::new(Self {
                available: self.available,
                conditions,
                dependencies: self.dependencies.clone(),
            })
        })
    }

    pub(crate) fn merge(self: &mut Arc<Self>, incoming: &Self) -> bool {
        let dependencies = incoming
            .dependencies
            .difference(&self.dependencies)
            .cloned()
            .collect::<Vec<_>>();

        let conditions = incoming
            .conditions
            .iter()
            .filter(|(condition, guarantee)| {
                !self
                    .conditions
                    .get(*condition)
                    .is_some_and(|retained| retained.contains(guarantee))
            })
            .collect::<Vec<_>>();

        if dependencies.is_empty() && conditions.is_empty() && (!incoming.available || self.available) {
            return false;
        }

        let witness = Arc::make_mut(self);

        witness.available |= incoming.available;
        witness.dependencies.extend(dependencies);

        for (condition, guarantee) in conditions {
            witness.conditions.entry(condition.clone()).or_default().extend(guarantee);
        }

        true
    }
}

impl super::ExecutionCallEvidence {
    pub(super) fn joined_conditions(
        &self,
        rename: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
        rename_owner: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
    ) -> Option<Self> {
        let rename_arguments = |arguments: &BTreeMap<crate::ValueName, ExecutionCondition>| {
            arguments
                .iter()
                .map(|(place, value)| (place.clone(), rename(value)))
                .collect::<BTreeMap<_, _>>()
        };

        let arguments = rename_arguments(&self.arguments);

        let failure_rows = self
            .try_map_failure_guards(|value| Ok::<_, std::convert::Infallible>(rename(value)))
            .expect("value substitution is total");

        let mut witness_inputs = self
            .witness_inputs
            .iter()
            .map(|(carrier, witness)| (carrier.clone(), Arc::clone(witness)))
            .collect::<ExecutionWitnesses>();

        rename_witnesses(&mut witness_inputs, rename, rename_owner);

        let witness_inputs = witness_inputs.into_iter().collect::<BTreeMap<_, _>>();

        let witness_allocations = self
            .witness_allocations
            .iter()
            .filter_map(|(condition, owner)| {
                let owner = rename_owner(owner);
                let condition = rename(condition);

                (condition != ExecutionCondition::unknown() && witness_inputs.contains_key(&owner))
                    .then_some((condition, owner))
            })
            .collect();

        let extracted_values = self
            .extracted_values
            .iter()
            .map(|(term, value)| (*term, rename(value)))
            .collect();

        let rename_facts = |facts: &BTreeSet<(ExecutionCondition, bool)>| {
            facts
                .iter()
                .flat_map(|(condition, holds)| {
                    let mut renamed = BTreeSet::new();

                    rename(condition).assume(*holds, &mut renamed);

                    renamed
                })
                .collect::<super::ExecutionAssumptions>()
        };

        let assumptions = rename_facts(&self.assumptions);
        let trusted_assumptions = rename_facts(&self.trusted_assumptions);

        let addresses = self
            .addresses
            .iter()
            .map(|(place, addresses)| {
                (
                    place.clone(),
                    addresses
                        .iter()
                        .map(|(address, owners)| (rename(address), owners.clone()))
                        .collect(),
                )
            })
            .collect();

        if arguments == self.arguments
            && failure_rows == self.failure_rows
            && witness_inputs == self.witness_inputs
            && witness_allocations == self.witness_allocations
            && extracted_values == self.extracted_values
            && assumptions == self.assumptions
            && trusted_assumptions == self.trusted_assumptions
            && addresses == self.addresses
        {
            return None;
        }

        // Reuse each mapped field once, without copying the original historical context first.
        Some(Self {
            failure_rows,
            implementation_witnesses: Arc::clone(&self.implementation_witnesses),
            arguments,
            witness_inputs,
            witness_allocations,
            extracted_values,
            assumptions,
            trusted_assumptions,
            addresses,
            owned_inputs: Arc::clone(&self.owned_inputs),
            input_borrow_kinds: self.input_borrow_kinds.clone(),
            input_ordinals: self.input_ordinals.clone(),
            borrow_owners: self.borrow_owners.clone(),
            anonymous_target: self.anonymous_target.clone(),
            trusted_boundary: self.trusted_boundary,
            pending_execution: self.pending_execution,
            storage_unchanged: self.storage_unchanged,
            types: Arc::clone(&self.types),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ExecutionWitness;
    use crate::{ExecutionCondition, ExecutionPlace, ValueName};
    use std::collections::BTreeSet;

    #[test]
    fn merging_witnesses_retains_all_possible_address_owners_and_reports_new_edges() {
        let carrier_condition = ExecutionCondition::boolean(true);

        let address = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));

        let mut target = std::sync::Arc::new(ExecutionWitness::default());

        for ordinal in [1, 2] {
            let owner = ExecutionPlace::slot(ordinal);
            let mut incoming = ExecutionWitness::default();

            incoming
                .conditions
                .entry(carrier_condition.clone())
                .or_default()
                .addresses
                .insert(address.clone(), BTreeSet::from([owner]));

            assert!(target.merge(&incoming));
            assert!(!target.merge(&incoming));
        }

        assert_eq!(target.conditions[&carrier_condition].addresses[&address].len(), 2);
    }
}
