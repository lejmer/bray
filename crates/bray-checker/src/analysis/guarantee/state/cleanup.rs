use std::collections::BTreeSet;

use super::admission::{private_admission_facts, stable_private_frame_witnesses};
use super::model::ExecutionState;
use super::witnesses::observes_carried_referent;
use crate::ExecutionCondition;

impl ExecutionState {
    /// Reusing a finite evaluation identity must not revive a previous iteration's evidence.
    pub(in crate::analysis::guarantee) fn retire_evaluation(&mut self, mutation: bray_bound_tree::StorageMutation) {
        let stale = |value: &ExecutionCondition| value.depends_on(mutation);

        self.current.retire_availability(mutation);

        self.owned_results.retain(|value| !stale(value));

        self.witnesses.retain(|value, witness| {
            if stale(value) {
                return false;
            }

            witness
                .retain_conditions(|condition, guarantee| !stale(condition) && !guarantee.addresses.keys().any(stale));

            !witness.conditions.is_empty() || !witness.dependencies.is_empty()
        });

        self.trusted_assumptions.retain(|(condition, _)| !stale(condition));

        self.assumptions.retain(|(condition, _)| !stale(condition));

        self.allocation_owners
            .retain(|condition, owner| !stale(condition) && !stale(owner));

        self.entries.update_values(|_, entry| {
            if entry.observes_retiring_evaluation(&stale) {
                std::sync::Arc::make_mut(entry).retire_evaluation(mutation, &stale);
            }
        });

        self.update_stored_values(ExecutionCondition::mapping_frames(
            |_| true,
            |_, frame| Some(frame.retire_evaluation(mutation, &stale)),
        ));

        self.current.update_values(|value| value.without_evaluation(mutation));

        for values in [&mut self.expressions, &mut self.pending_results] {
            values.update_values(|_, value| *value = value.without_evaluation(mutation));
        }
    }

    /// Renumbers every join path from `first` on by `by` in the facts, the trusted facts and the witnesses, the
    /// records that [`Self::retire_join_paths`] reaches before an operation copies the names elsewhere.
    pub(in crate::analysis::guarantee) fn shift_join_paths(&mut self, first: u32, by: u32) {
        let shift = |condition: &ExecutionCondition| condition.shift_join_paths(first, by);

        self.assumptions.rename(shift);
        self.trusted_assumptions.rename(shift);

        self.witnesses.update_values(|_, witness| {
            if witness.conditions.keys().any(|condition| condition.last_join_path() >= first) {
                let witness = std::sync::Arc::make_mut(witness);

                witness.conditions = std::mem::take(&mut witness.conditions)
                    .into_iter()
                    .map(|(condition, guarantee)| (shift(&condition), guarantee))
                    .collect();
            }
        });

        self.join_paths += by;

        if let Some((_, names)) = &mut self.open_join {
            *names = names.start + by..names.end + by;
        }
    }

    /// Forgets every fact that names a join path after `last`, so that the joins after it can take their numbers
    /// again. Reports whether any fact was forgotten.
    pub(in crate::analysis::guarantee) fn retire_join_paths(&mut self, last: u32) -> bool {
        let stale = |condition: &ExecutionCondition| condition.last_join_path() > last;

        let before = (
            self.assumptions.clone(),
            self.trusted_assumptions.clone(),
            self.witnesses.clone(),
        );

        self.join_paths = last;

        self.assumptions.retain(|(condition, _)| !stale(condition));

        self.trusted_assumptions.retain(|(condition, _)| !stale(condition));

        self.witnesses.retain(|_, witness| {
            witness.retain_conditions(|condition, _| !stale(condition));

            !witness.conditions.is_empty() || !witness.dependencies.is_empty()
        });

        let mut changed = before
            != (
                self.assumptions.clone(),
                self.trusted_assumptions.clone(),
                self.witnesses.clone(),
            );

        self.entries.update_values(|_, entry| {
            let previous = std::sync::Arc::clone(entry);

            entry.retire_join_paths(last);

            changed |= !std::sync::Arc::ptr_eq(&previous, entry);
        });

        self.update_stored_values(ExecutionCondition::mapping_frames(
            |_| true,
            |_, frame| {
                let retired = frame.retire_join_paths(last);

                changed |= !std::sync::Arc::ptr_eq(frame, &retired);

                Some(retired)
            },
        ));

        if let Some((_, failure)) = &mut self.admitted_failure {
            changed |= std::sync::Arc::make_mut(failure).retire_join_paths(last);
        }

        changed
    }

    pub(in crate::analysis::guarantee) fn invalidate_cleanup(
        &mut self,
        stable_values: &crate::execution_guarantees::ObservationSet,
        stable_owners: &crate::execution_guarantees::RetainedSnapshots,
        admitted: Option<bray_bound_tree::BoundExecutionSite>,
        spatial_arguments: impl Fn(bray_symbols::PredicateDefinitionSymbolId) -> Option<&'static [usize]>,
    ) {
        self.refine_witnesses();

        let retained_owner = |value: &ExecutionCondition| stable_owners.retains_owner(value);

        let allocations = self.preserved_allocation_clauses(stable_values, stable_owners, spatial_arguments);

        let retains_contents = crate::execution_guarantees::memoize_condition(|condition| {
            condition.observes_only(|value| stable_values.preserves(value) || allocations.contains(value))
        });

        let retains_clause = |owner: &ExecutionCondition,
                              condition: &ExecutionCondition,
                              support: &crate::execution_guarantees::ExecutionGuarantee,
                              independent: bool| {
            retains_contents(condition)
                && (retained_owner(owner)
                    || support.addresses.is_empty()
                        && stable_owners
                            .retains_witness_carrier(owner, |referent| observes_carried_referent(condition, referent))
                    || independent
                        && !support.witness
                        && !support.addresses.is_empty()
                        && support
                            .addresses
                            .iter()
                            .all(|(address, owners)| owners.is_empty() && stable_values.preserves(address)))
        };

        let admitted_witnesses = self.admitted_private_witnesses(admitted);
        let retained_witnesses = stable_private_frame_witnesses(stable_values, stable_owners);

        let is_admitted = |witness: &std::sync::Arc<crate::execution_guarantees::ExecutionWitness>| {
            admitted_witnesses
                .iter()
                .any(|admitted| std::sync::Arc::ptr_eq(admitted, witness))
        };

        let keeps_private_support = |witness: &std::sync::Arc<crate::execution_guarantees::ExecutionWitness>| {
            is_admitted(witness) || retained_witnesses.contains(&std::sync::Arc::as_ptr(witness))
        };

        self.assumptions
            .retain(|(condition, _)| !condition.observes_live(None) || retains_contents(condition));

        let mut retained = BTreeSet::new();

        let proof = self.proofs.proof(&self.trusted_assumptions, &self.assumptions);

        self.witnesses.retain(|carrier, witness| {
            let independent = witness.dependencies.is_empty();

            witness.retain_conditions(|condition, support| retains_clause(carrier, condition, support, independent));

            // Availability says the carrier can be used, not that every possible
            // clause was proved on this path. Preserve only established truth.
            for condition in witness
                .conditions
                .keys()
                .filter(|condition| witness.available && proof.decide(condition) == Some(true))
            {
                condition.clone().assume(true, &mut retained);
            }

            !witness.conditions.is_empty()
        });

        // Opaque predicates cannot observe mutable state absent from their arguments.
        // Preserve established facts with no observations and unchanged ordinary
        // guards. A predicate observing a value still needs its complete witness.
        let preserves = |fact: &(ExecutionCondition, bool)| {
            retained.contains(fact)
                || fact.0.observes_only(|_| false)
                || (retains_contents(&fact.0)
                    && fact.0.observations().all(|value| {
                        !matches!(
                            value.kind(),
                            crate::ExecutionConditionKind::Predicate(_, _, _)
                                | crate::ExecutionConditionKind::Call(_, _, _, _, _)
                        ) || value.observes_only(|_| false)
                    }))
        };

        // Private moved inputs retain historical entry facts while child execution
        // owns their authority. Completion still requires their surviving live witness.
        let preserves_owned = |fact: &(ExecutionCondition, bool),
                               owners: &crate::execution_guarantees::RetainedSnapshots,
                               admission: &BTreeSet<(ExecutionCondition, bool)>| {
            preserves(fact)
                || admission.contains(fact)
                || (retains_contents(&fact.0) && fact.0.observations().any(|value| owners.retains_owner(value)))
        };

        self.trusted_assumptions.retain(preserves);

        self.allocation_owners
            .retain(|condition, owner| retains_contents(condition) && retained_owner(owner));

        // Entry mutation keeps the analysis cache shared without borrowing the mutable state.
        let proofs = std::sync::Arc::clone(&self.proofs);

        let support_changes = |entry: &crate::ExecutionCallEvidence| {
            entry.witness_inputs.iter().any(|(owner, witness)| {
                !keeps_private_support(witness)
                    && (witness.conditions.is_empty() && !retained_owner(owner)
                        || witness.conditions.iter().any(|(condition, support)| {
                            !retains_clause(owner, condition, support, witness.dependencies.is_empty())
                        }))
            })
        };

        self.update_entry_snapshots(
            |entry| {
                if !entry.pending_execution {
                    return support_changes(entry).then_some(None);
                }

                let prepare_private = || {
                    let owners = entry
                        .owned_arguments()
                        .collect::<crate::execution_guarantees::RetainedSnapshots>();

                    let admission = private_admission_facts(
                        entry,
                        entry.witness_inputs.values().filter(|witness| keeps_private_support(witness)),
                        &proofs,
                    );

                    (owners, admission)
                };

                let mut private = None;

                let needs_update = support_changes(entry)
                    || entry.trusted_boundary
                    || entry.assumptions.iter().any(|(condition, _)| !retains_contents(condition))
                    || entry.trusted_assumptions.iter().filter(|fact| !preserves(fact)).any(|fact| {
                        let (owners, admission) = private.get_or_insert_with(prepare_private);

                        !preserves_owned(fact, owners, admission)
                    });

                needs_update.then(|| Some(private.unwrap_or_else(prepare_private)))
            },
            |entry, private| {
                if let Some((owners, admission)) = private {
                    entry.assumptions.retain(|(condition, _)| retains_contents(condition));

                    entry
                        .trusted_assumptions
                        .retain(|fact| preserves_owned(fact, &owners, &admission));

                    entry.trusted_boundary = false;
                }

                entry.witness_inputs.retain(|owner, witness| {
                    if keeps_private_support(witness) {
                        return true;
                    }

                    let independent = witness.dependencies.is_empty();

                    witness
                        .retain_conditions(|condition, support| retains_clause(owner, condition, support, independent));

                    !witness.conditions.is_empty() || !witness.dependencies.is_empty() && retained_owner(owner)
                });

                entry.witness_allocations.retain(|condition, owner| {
                    entry
                        .witness_inputs
                        .get(owner)
                        .is_some_and(|witness| is_admitted(witness) || retains_contents(condition))
                });
            },
        );
    }
}
