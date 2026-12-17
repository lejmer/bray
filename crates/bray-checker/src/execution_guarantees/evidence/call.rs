use std::sync::Arc;

use super::super::ExecutionCondition as Condition;
use super::model::{ExecutionCallEvidence, ExecutionFailureRow};

impl ExecutionCallEvidence {
    pub(crate) fn try_map_failure_guards<E>(
        &self,
        mut map: impl FnMut(&Condition) -> Result<Condition, E>,
    ) -> Result<Option<Arc<[ExecutionFailureRow]>>, E> {
        let Some(rows) = &self.failure_rows else {
            return Ok(None);
        };

        let mut mapped = None;

        for (index, row) in rows.iter().enumerate() {
            let Some(guard) = &row.guard else {
                continue;
            };

            let updated = map(guard)?;

            if updated != *guard {
                mapped.get_or_insert_with(|| rows.to_vec())[index].guard = Some(updated);
            }
        }

        Ok(Some(mapped.map_or_else(|| Arc::clone(rows), Arc::from)))
    }

    pub(crate) fn conditions(&self) -> impl Iterator<Item = &Condition> {
        self.arguments
            .values()
            .chain(
                self.failure_rows
                    .iter()
                    .flat_map(|rows| rows.iter().filter_map(|row| row.guard.as_ref())),
            )
            .chain(self.witness_inputs.keys())
            .chain(self.witness_inputs.values().flat_map(|witness| {
                witness
                    .conditions
                    .iter()
                    .flat_map(|(condition, guarantee)| std::iter::once(condition).chain(guarantee.addresses.keys()))
            }))
            .chain(self.witness_allocations.keys())
            .chain(self.extracted_values.values())
            .chain(self.addresses.values().flat_map(|addresses| addresses.keys()))
            .chain(self.assumptions.iter().map(|(condition, _)| condition))
            .chain(self.trusted_assumptions.iter().map(|(condition, _)| condition))
    }

    /// Instantiates call identities in captured values without changing the reusable entry snapshot.
    pub(crate) fn try_map_conditions<E>(
        &self,
        mut map: impl FnMut(&super::super::ExecutionCondition) -> Result<super::super::ExecutionCondition, E>,
    ) -> Result<Self, E> {
        let mut mapped = Self {
            failure_rows: self.try_map_failure_guards(&mut map)?,
            implementation_witnesses: Arc::clone(&self.implementation_witnesses),
            owned_inputs: Arc::clone(&self.owned_inputs),
            input_borrow_kinds: self.input_borrow_kinds.clone(),
            input_ordinals: self.input_ordinals.clone(),
            borrow_owners: self.borrow_owners.clone(),
            anonymous_target: self.anonymous_target.clone(),
            trusted_boundary: self.trusted_boundary,
            pending_execution: self.pending_execution,
            storage_unchanged: self.storage_unchanged,
            ..Self::default()
        };

        mapped.arguments = self
            .arguments
            .iter()
            .map(|(place, value)| Ok((place.clone(), map(value)?)))
            .collect::<Result<_, E>>()?;

        mapped.witness_inputs = self
            .witness_inputs
            .iter()
            .map(|(owner, witness)| Ok((map(owner)?, witness.try_map_conditions(&mut map)?)))
            .collect::<Result<_, E>>()?;

        mapped.witness_allocations = self
            .witness_allocations
            .iter()
            .map(|(condition, owner)| Ok((map(condition)?, map(owner)?)))
            .collect::<Result<_, E>>()?;

        mapped.extracted_values = self
            .extracted_values
            .iter()
            .map(|(term, value)| Ok((*term, map(value)?)))
            .collect::<Result<_, E>>()?;

        // Proof queries retain the physical dependencies of each independently mapped address.
        for (place, addresses) in &self.addresses {
            let mapped_addresses = mapped.addresses.entry(place.clone()).or_default();

            for (address, owners) in addresses {
                mapped_addresses
                    .entry(map(address)?)
                    .or_default()
                    .extend(owners.iter().cloned());
            }
        }

        mapped.assumptions = self.assumptions.try_map(&mut map)?;

        mapped.trusted_assumptions = self.trusted_assumptions.try_map(&mut map)?;

        Ok(mapped)
    }
}
