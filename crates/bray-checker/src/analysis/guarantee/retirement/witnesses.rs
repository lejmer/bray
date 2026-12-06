use super::super::state::ExecutionState;
use crate::ExecutionCondition;
use crate::execution_guarantees::{RetainedSnapshots, memoize_condition, memoize_observations};
use std::collections::BTreeSet;
use std::sync::Arc;

impl ExecutionState {
    pub(in crate::analysis) fn retire_captured_storage(
        &mut self,
        retirements: &[(bray_bound_tree::StorageTarget, bray_bound_tree::StorageValueRetirement)],
    ) {
        use bray_bound_tree::StorageValueRetirement;

        if retirements.iter().any(|(_, scope)| *scope != StorageValueRetirement::Backing) {
            self.update_stored_values(ExecutionCondition::retiring_storage(retirements));
        }

        if retirements.iter().any(|(_, scope)| *scope == StorageValueRetirement::Backing) {
            self.retire_witness_dependencies(&|place| {
                let crate::execution_guarantees::PlaceRoot::Pointee { target, .. } = &place.root else {
                    return false;
                };

                retirements.iter().any(|(expired, scope)| scope.ends_backing(expired, target))
            });
        }
    }

    pub(super) fn retire_entry_context(
        &mut self,
        revokes: &impl Fn(&ExecutionCondition) -> bool,
        retired: &BTreeSet<(ExecutionCondition, bool)>,
        owner_revoked: &impl Fn(&ExecutionCondition, &crate::execution_guarantees::ExecutionWitness) -> bool,
        retains_clause: &impl Fn(
            &ExecutionCondition,
            &ExecutionCondition,
            &crate::execution_guarantees::ExecutionGuarantee,
        ) -> bool,
        extraction: Option<(bray_bound_tree::BoundExecutionSite, &RetainedSnapshots)>,
    ) {
        let private = extraction
            .filter(|(_, moved)| !moved.is_empty())
            .map_or_else(Vec::new, |(site, _)| self.admitted_private_witnesses(Some(site)));

        let is_private = |identity| private.iter().any(|witness| Arc::as_ptr(witness) == identity);

        let retained = memoize_condition(|condition| {
            extraction.is_some_and(|(_, moved)| {
                condition.observes_only(|value| {
                    matches!(value.kind(), crate::ExecutionConditionKind::Borrowed(observed)
                if moved.retains_inline_contents(observed))
                })
            })
        });

        let clause_revoked = |pending,
                              owner: &ExecutionCondition,
                              condition: &ExecutionCondition,
                              support: &crate::execution_guarantees::ExecutionGuarantee,
                              identity| {
            support.addresses.keys().any(revokes)
                || revokes(condition)
                    && (pending || !support.addresses.is_empty() || !is_private(identity) || !retained(condition))
                    && !retains_clause(owner, condition, support)
        };

        let owner_revoked =
            |pending, owner: &ExecutionCondition, witness: &crate::execution_guarantees::ExecutionWitness| {
                owner_revoked(owner, witness)
                    && !witness
                        .conditions
                        .iter()
                        .any(|(condition, support)| retains_clause(owner, condition, support))
                    && (pending
                        || !is_private(std::ptr::from_ref(witness))
                        || !extraction.is_some_and(|(_, moved)| moved.retains_owner(owner)))
            };

        let facts_revoked = |entry: &crate::ExecutionCallEvidence| {
            entry.pending_execution
                && entry
                    .assumptions
                    .iter()
                    .chain(&entry.trusted_assumptions)
                    .any(|fact| revokes(&fact.0) || retired.contains(fact))
        };

        self.update_entry_snapshots(
            |entry| {
                let pending = entry.pending_execution;

                (facts_revoked(entry)
                    || entry.witness_support_revoked(
                        &|owner, witness| owner_revoked(pending, owner, witness),
                        &|owner, condition, support, identity| {
                            clause_revoked(pending, owner, condition, support, identity)
                        },
                    ))
                .then_some(())
            },
            |entry, ()| {
                let pending = entry.pending_execution;

                entry.revoke_witness_support(
                    &|owner, witness| owner_revoked(pending, owner, witness),
                    &|owner, condition, support, identity| clause_revoked(pending, owner, condition, support, identity),
                );

                if entry.pending_execution {
                    let mut witnessed = BTreeSet::new();

                    for condition in entry
                        .witness_inputs
                        .values()
                        .filter(|witness| witness.available)
                        .flat_map(|witness| witness.conditions.keys())
                    {
                        condition.clone().assume(true, &mut witnessed);
                    }

                    let retain_fact = |fact: &(ExecutionCondition, bool)| {
                        witnessed.contains(fact) || !revokes(&fact.0) && !retired.contains(fact)
                    };

                    entry.assumptions.retain(&retain_fact);
                    entry.trusted_assumptions.retain(retain_fact);
                }
            },
        );
    }

    pub(in crate::analysis::guarantee) fn exclude_live_witnesses(
        &self,
        retired: &mut BTreeSet<(ExecutionCondition, bool)>,
    ) {
        for condition in self.live_witness_conditions() {
            if retired.is_empty() {
                break;
            }

            condition.clone().assume_with(true, &mut |condition, holds| {
                retired.remove(&(condition, holds));
            });
        }
    }

    pub(super) fn live_witness_conditions(&self) -> impl Iterator<Item = &ExecutionCondition> {
        self.witnesses
            .values()
            .filter(|witness| witness.available)
            .flat_map(|witness| witness.conditions.keys())
    }

    fn retire_witness_dependencies(&mut self, expired: &impl Fn(&crate::ExecutionPlace) -> bool) {
        let mut retired = BTreeSet::new();

        let address_support_expired = |guarantee: &crate::execution_guarantees::ExecutionGuarantee| {
            guarantee.addresses.values().flatten().any(expired)
        };

        self.witnesses.retain(|carrier, witness| {
            // A scoped view expires without changing the independently held
            // referent. Root-bound address clauses expire at this same boundary.
            if matches!(
                carrier.ownership_identity(),
                Some((crate::execution_guarantees::ExecutionObservationKind::Reference, _))
            ) && witness.dependencies.iter().any(expired)
            {
                for condition in witness.conditions.keys() {
                    condition.clone().assume(true, &mut retired);
                }

                return false;
            }

            witness.retain_conditions(|condition, guarantee| {
                if address_support_expired(guarantee) {
                    condition.clone().assume(true, &mut retired);

                    false
                } else {
                    true
                }
            });

            !witness.conditions.is_empty() || !witness.dependencies.is_empty()
        });

        self.exclude_live_witnesses(&mut retired);

        self.trusted_assumptions.retain(|fact| !retired.contains(fact));

        self.allocation_owners
            .retain(|condition, _| !retired.contains(&(condition.clone(), true)));

        let owner_revoked = |_: &ExecutionCondition, witness: &crate::execution_guarantees::ExecutionWitness| {
            witness.dependencies.iter().any(expired)
        };

        let clause_revoked = |_: &ExecutionCondition,
                              _: &ExecutionCondition,
                              guarantee: &crate::execution_guarantees::ExecutionGuarantee,
                              _| { address_support_expired(guarantee) };

        self.update_entry_snapshots(
            |entry| {
                (entry.witness_support_revoked(&owner_revoked, &clause_revoked)
                    || entry
                        .addresses
                        .values()
                        .flat_map(|addresses| addresses.values().flatten())
                        .any(expired)
                    || entry.pending_execution
                        && entry
                            .assumptions
                            .iter()
                            .chain(&entry.trusted_assumptions)
                            .any(|fact| retired.contains(fact)))
                .then_some(())
            },
            |entry, ()| {
                entry.revoke_witness_support(&owner_revoked, &clause_revoked);

                entry.addresses.retain(|_, addresses| {
                    addresses.retain(|_, places| !places.iter().any(expired));

                    !addresses.is_empty()
                });

                if entry.pending_execution {
                    entry.assumptions.retain(|fact| !retired.contains(fact));
                    entry.trusted_assumptions.retain(|fact| !retired.contains(fact));
                }
            },
        );
    }

    pub(in crate::analysis::guarantee) fn invalidate_trusted_roots(&mut self, roots: &BTreeSet<crate::PlaceRoot>) {
        if roots.is_empty() {
            return;
        }

        let observes_root = memoize_observations(
            |value| matches!(value.kind(), crate::ExecutionConditionKind::Input(name) if name.initial_root().is_some_and(|root| roots.contains(root))),
            |_| false,
        );

        self.assumptions
            .retain(|(condition, _)| !condition.observes_live_where(&observes_root, |_| false));

        self.retire_witness_dependencies(&|place| roots.contains(&place.root));

        let dependent = self
            .witnesses
            .iter()
            .filter(|(_, witness)| witness.dependencies.iter().any(|owner| roots.contains(&owner.root)))
            .map(|(carrier, _)| carrier.clone())
            .collect::<Vec<_>>();

        self.invalidate_trusted_values(dependent);
    }
}
