use std::sync::Arc;

use super::super::ExecutionCondition as Condition;
use super::model::{ExecutionCallEvidence, ExecutionFailureRow, UnprovenExecutionCondition};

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

    /// Reads the logical facts of the admitted invocation without physical capture metadata.
    pub(crate) fn proof_facts(
        facts: &std::collections::BTreeSet<(super::super::ExecutionCondition, bool)>,
    ) -> impl Iterator<Item = (super::super::ExecutionCondition, bool)> + '_ {
        facts
            .iter()
            .map(|(condition, holds)| (condition.without_captured_storage(), *holds))
    }

    /// Captures only constant argument values, with no trusted authority or runtime execution lane.
    pub fn from_constants(
        values: &bray_symbols::SemanticValueStore,
        arguments: &[bray_symbols::ConstantValueId],
    ) -> Self {
        Self {
            arguments: arguments
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    (
                        super::super::ValueName::argument(bray_symbols::SymbolOrdinal::new(
                            u32::try_from(index).expect("constant call argument index fits its signature"),
                        )),
                        super::super::ExecutionCondition::from_constant(values, *value),
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Retains the implementation choices selected for this invocation.
    pub fn with_implementation_witnesses(
        mut self,
        witnesses: impl IntoIterator<Item = bray_symbols::ImplementationInstanceId>,
    ) -> Self {
        self.implementation_witnesses = witnesses.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Returns the selected invocation's implementation choices.
    pub fn implementation_witnesses(&self) -> &[bray_symbols::ImplementationInstanceId] {
        &self.implementation_witnesses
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

        mapped.arguments = super::super::call_proof::map_arguments(&self.arguments, &mut map)?;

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

    /// Exact local callable body established by the entry value flow, if known.
    pub fn anonymous_target(&self) -> Option<&bray_bound_tree::BoundUnitKey> {
        self.anonymous_target.as_ref()
    }
    /// Borrows the inputs that obligation selection reads.
    pub fn proof_inputs(&self) -> super::super::ExecutionCallProof<'_> {
        super::super::ExecutionCallProof::new(self, None)
    }

    /// Proves every entry condition, retaining the first condition and its actual arguments on failure.
    pub fn prove_requirements<'a>(
        &self,
        conditions: impl IntoIterator<Item = &'a super::super::ExecutionCondition>,
    ) -> Result<(), UnprovenExecutionCondition> {
        self.proof_inputs().prove_requirements(conditions)
    }

    /// Proves every trusted obligation from the captured live evidence.
    pub fn prove_trusted_requirements(
        &self,
        conditions: &[super::super::ExecutionCondition],
    ) -> Result<(), UnprovenExecutionCondition> {
        self.proof_inputs().prove_trusted_requirements(conditions)
    }

    /// Checks a declaration's own inputs against captured receiver-first arguments.
    pub fn prove_trusted_with_inputs(
        &self,
        conditions: &[super::super::ExecutionCondition],
        inputs: &[bray_bound_tree::BoundReferenceTarget],
    ) -> Result<(), UnprovenExecutionCondition> {
        self.proof_inputs().prove_trusted_with_inputs(conditions, inputs)
    }
}

#[cfg(test)]
mod tests {
    use crate::{ExecutionCondition, ValueName};

    use super::super::ExecutionCallEvidence;

    #[test]
    fn failed_entry_proofs_retain_the_requirement_and_actual_value() {
        let input = ValueName::argument(bray_symbols::SymbolOrdinal::new(0));
        let required = ExecutionCondition::new(crate::ExecutionConditionKind::Input(input.clone()));

        for actual in [
            ExecutionCondition::boolean(false),
            ExecutionCondition::unknown(),
        ] {
            let mut entry = ExecutionCallEvidence::default();

            entry.arguments.insert(input.clone(), actual.clone());

            let failure = entry
                .prove_requirements([&required])
                .expect_err("unproven input cannot supply authority");

            assert_eq!(failure.required(), &required);
            assert_eq!(failure.actual(), &actual);
        }

        let mut entry = ExecutionCallEvidence::default();

        entry.arguments.insert(input, ExecutionCondition::boolean(true));

        assert!(entry.prove_requirements([&required]).is_ok());
    }
}
