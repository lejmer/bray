use std::sync::Arc;

use super::model::{ExecutionCallEvidence, ExecutionFailureRow, MemoryAccessProof};

impl ExecutionCallEvidence {
    pub(crate) fn intersect(&mut self, other: &Self, cache: &super::super::ExecutionProofCache) -> bool {
        self.intersect_guarded(other, cache, None)
    }

    pub(in crate::execution_guarantees) fn intersect_guarded(
        &mut self,
        other: &Self,
        cache: &super::super::ExecutionProofCache,
        selections: Option<[&std::collections::BTreeSet<(super::super::ExecutionCondition, bool)>; 2]>,
    ) -> bool {
        assert_eq!(
            self.implementation_witnesses, other.implementation_witnesses,
            "a selected invocation retains its implementation choices across control flow"
        );

        assert_eq!(
            self.owned_inputs, other.owned_inputs,
            "one checked invocation retains its input ownership modes"
        );

        assert_eq!(
            self.input_borrow_kinds, other.input_borrow_kinds,
            "one checked invocation retains its input borrow authority"
        );

        assert_eq!(
            self.input_ordinals, other.input_ordinals,
            "one checked invocation retains its formal input mapping"
        );

        let before = (
            self.anonymous_target.is_some(),
            self.trusted_boundary,
            self.pending_execution,
            self.storage_unchanged,
            self.memory_access,
            self.assumptions.len(),
            self.trusted_assumptions.len(),
            self.arguments.len(),
            self.witness_inputs.len(),
            self.witness_allocations.len(),
            self.extracted_values.len(),
            self.callee_paths.is_some(),
        );

        let mut addresses_changed = false;
        let mut borrow_support_changed = false;

        self.storage_unchanged &= other.storage_unchanged;

        // Each path admitted the callee under its own names, and neither set is fresh on the other path.
        if self.callee_paths != other.callee_paths {
            self.callee_paths = None;
        }

        self.memory_access = self.memory_access.zip(other.memory_access).map(|(left, right)| {
            if left == right {
                left
            } else {
                MemoryAccessProof::Initialized
            }
        });

        self.borrow_owners.retain(|ordinal, owners| {
            let Some(incoming) = other.borrow_owners.get(ordinal) else {
                borrow_support_changed = true;

                return false;
            };

            if incoming.as_ref() != owners.as_ref() {
                let joined = bray_base::sorted_unique_shared_slice(owners.iter().chain(incoming.iter()).cloned());

                if joined.as_ref() != owners.as_ref() {
                    *owners = joined;
                    borrow_support_changed = true;
                }
            }

            true
        });

        self.addresses.retain(|input, addresses| {
            let Some(incoming) = other.addresses.get(input) else {
                addresses_changed = true;

                return false;
            };

            addresses.retain(|address, owners| {
                let Some(incoming) = incoming.get(address) else {
                    addresses_changed = true;

                    return false;
                };

                let count = owners.len();

                owners.extend(incoming.iter().cloned());
                addresses_changed |= owners.len() != count;

                true
            });

            !addresses.is_empty()
        });

        if self.anonymous_target != other.anonymous_target {
            self.anonymous_target = None;
        }

        self.trusted_boundary &= other.trusted_boundary;
        self.pending_execution |= other.pending_execution;

        let mut arguments_changed = false;
        let mut joined_facts = Vec::new();

        // A frame's selector constrains its own incoming capture. Use those
        // facts while joining values. The joined entry retains its common facts.
        let selected = selections.map(|[left, right]| {
            [(&self.assumptions, left), (&other.assumptions, right)].map(|(assumptions, selection)| {
                let mut assumptions = assumptions.clone();

                assumptions.extend(selection.iter().cloned());

                assumptions
            })
        });

        let left = cache.ordinary_proof(selected.as_ref().map_or(&self.assumptions, |proof| &proof[0]));

        let right = cache.ordinary_proof(selected.as_ref().map_or(&other.assumptions, |proof| &proof[1]));

        let outputs_changed = self.outputs.intersect(&other.outputs, (&left, &right));

        for (place, value) in &mut self.arguments {
            let incoming = other.arguments.get(place);

            if incoming == Some(value) {
                continue;
            }

            // Invocation entries use the same snapshot join as current values.
            // Loss of contents knowledge does not retire a common carrier or loan.
            let joined = incoming.map_or_else(super::super::ExecutionCondition::unknown, |incoming| {
                super::super::common_components(value, incoming, None, (&left, &right), &mut joined_facts, &mut {
                    super::super::ExecutionCondition::WORK_LIMIT
                })
            });

            if *value != joined {
                *value = joined;
                arguments_changed = true;
            }
        }

        let mut assumptions_changed = self.assumptions.intersect_with(&other.assumptions);

        for fact in joined_facts {
            assumptions_changed |= self.assumptions.insert(fact);
        }

        self.trusted_assumptions
            .retain(|condition| other.trusted_assumptions.contains(condition));

        let witnesses_changed = self.intersect_witness_inputs(other);

        self.extracted_values
            .retain(|term, value| other.extracted_values.get(term) == Some(value));

        let failures = match (self.failure_rows.as_deref(), other.failure_rows.as_deref()) {
            (Some(left), Some(right)) if left == right => self.failure_rows.clone(),
            (Some(left), Some(right)) => {
                let mut rows = std::collections::BTreeMap::<_, ExecutionFailureRow>::new();

                for row in left.iter().chain(right) {
                    rows.entry(row.index)
                        .and_modify(|bound| {
                            assert_eq!(bound.kind, row.kind, "one admitted failure row retains its kind");

                            if bound.guard != row.guard {
                                bound.guard = None;
                            }
                        })
                        .or_insert_with(|| row.clone());
                }

                Some(rows.into_values().collect())
            }
            _ => None,
        };

        let failures_changed = self.failure_rows != failures;

        self.failure_rows = failures;

        addresses_changed
            || witnesses_changed
            || borrow_support_changed
            || failures_changed
            || outputs_changed
            || arguments_changed
            || assumptions_changed
            || before
                != (
                    self.anonymous_target.is_some(),
                    self.trusted_boundary,
                    self.pending_execution,
                    self.storage_unchanged,
                    self.memory_access,
                    self.assumptions.len(),
                    self.trusted_assumptions.len(),
                    self.arguments.len(),
                    self.witness_inputs.len(),
                    self.witness_allocations.len(),
                    self.extracted_values.len(),
                    self.callee_paths.is_some(),
                )
    }

    /// Keeps the witnesses that both paths admitted with what the evidence of both paths says, and the caller's values
    /// that either path captured. Returns whether a witness or a source changed.
    fn intersect_witness_inputs(&mut self, other: &Self) -> bool {
        let mut changed = false;

        self.witness_inputs.retain(|owner, witness| {
            let Some(incoming) = other.witness_inputs.get(owner) else {
                return false;
            };

            if incoming != witness {
                let joined = Arc::make_mut(witness);

                joined.available &= incoming.available;
                joined.dependencies.extend(incoming.dependencies.iter().cloned());

                joined
                    .conditions
                    .retain(|condition, guarantee| incoming.conditions.get(condition) == Some(guarantee));

                changed = true;
            }

            true
        });

        self.witness_allocations.retain(|condition, owner| {
            other.witness_allocations.get(condition) == Some(&*owner) && self.witness_inputs.contains_key(owner)
        });

        for (input, incoming) in &other.input_sources {
            let sources = self.input_sources.entry(input.clone()).or_default();
            let count = sources.len();

            sources.extend(incoming.iter().cloned());
            changed |= sources.len() != count;
        }

        changed
    }
}

#[cfg(test)]
mod tests {
    use crate::{ExecutionCondition, ExecutionPlace, ValueName};

    use super::super::ExecutionCallEvidence;

    #[test]
    fn joined_admission_requires_live_address_support_on_both_predecessors() {
        let argument = ValueName::argument(bray_symbols::SymbolOrdinal::new(0));

        let address = ExecutionCondition::new(crate::ExecutionConditionKind::Input(argument.clone()));

        let left = ExecutionPlace::slot(1);
        let right = ExecutionPlace::slot(2);

        let entry = |owner| ExecutionCallEvidence {
            arguments: [(argument.clone(), address.clone())].into(),
            addresses: [(argument.clone(), [(address.clone(), [owner].into())].into())].into(),
            ..Default::default()
        };

        let cache = crate::execution_guarantees::ExecutionProofCache::default();
        let mut joined = entry(left.clone());

        assert!(joined.intersect(&entry(right.clone()), &cache));
        assert_eq!(joined.addresses[&argument][&address], [left, right].into());

        let mut expired = joined.clone();

        expired.addresses.clear();

        assert!(joined.intersect(&expired, &cache));
        assert!(joined.addresses.is_empty());
    }

    #[test]
    fn joined_call_evidence_keeps_a_size_bound_that_both_predecessors_hold() {
        let input = |slot| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(slot)));
        let cache = crate::execution_guarantees::ExecutionProofCache::default();
        let mut joined = ExecutionCallEvidence::default();
        let mut other = ExecutionCallEvidence::default();

        joined.assumptions.insert_bound(input(0));
        joined.assumptions.insert_bound(input(1));
        other.assumptions.insert_bound(input(0));

        assert!(
            joined.intersect(&other, &cache),
            "dropping a bound that one side lacks is a change"
        );

        assert_eq!(joined.assumptions.bounds(), &[(input(0), true)].into());
        assert!(joined.assumptions.is_empty(), "a joined bound stays out of the premises");
        assert!(!joined.intersect(&other, &cache));
    }
}
