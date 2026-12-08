use crate::execution_guarantees::ExecutionSubstitution;

use bray_bound_tree::BoundExpressionId;

use super::model::ExecutionState;
use crate::ExecutionCondition;
use bray_base::PersistentMap;

fn merge_allocation_owner(
    owners: &mut PersistentMap<ExecutionCondition, ExecutionCondition>,
    condition: &ExecutionCondition,
    owner: &ExecutionCondition,
) -> bool {
    match owners.get(condition) {
        None => {
            owners.insert(condition.clone(), owner.clone());

            true
        }
        Some(previous) if previous != owner && !previous.is_unknown() => {
            owners.insert(condition.clone(), ExecutionCondition::unknown());

            true
        }
        Some(_) => false,
    }
}

/// Renames associations as if every renamed one were merged into an empty map.
/// Merging is order independent, so unchanged associations stay in place.
fn rename_allocation_owners(
    owners: &mut PersistentMap<ExecutionCondition, ExecutionCondition>,
    rename: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
    rename_identity: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
) {
    let moved = owners
        .iter()
        .filter_map(|(condition, owner)| {
            let renamed = (rename(condition), rename_identity(owner));

            (renamed.0 != *condition || renamed.1 != *owner || condition.is_unknown())
                .then(|| (condition.clone(), renamed))
        })
        .collect::<Vec<_>>();

    for (condition, _) in &moved {
        owners.remove(condition);
    }

    for (_, (condition, owner)) in moved {
        if !condition.is_unknown() {
            merge_allocation_owner(owners, &condition, &owner);
        }
    }
}

pub(in crate::analysis::guarantee) fn update_parent_observations(
    observations: &mut impl crate::execution_guarantees::ExecutionValues,
    place: &crate::ExecutionPlace,
    value: &ExecutionCondition,
) {
    for length in 0..place.projections.len() {
        let mut parent = place.clone();

        parent.projections = place.projections[..length].into();

        if let Some(snapshot) = observations.get_value_mut(&parent) {
            *snapshot = snapshot.with_component(&place.projections[length..], value.clone());
        }
    }
}

impl ExecutionState {
    /// Applies one shared rewrite to current values, private results and admitted evidence.
    pub(in crate::analysis::guarantee) fn update_stored_values(
        &mut self,
        mut update: impl FnMut(&ExecutionCondition) -> ExecutionCondition,
    ) {
        self.current.update_values(&mut update);

        Self::update_evaluated_values([&mut self.expressions, &mut self.pending_results], &mut self.entries, update);
    }

    fn update_evaluated_values(
        evaluated: [&mut PersistentMap<BoundExpressionId, ExecutionCondition>; 2],
        entries: &mut PersistentMap<bray_bound_tree::BoundExecutionSite, std::sync::Arc<crate::ExecutionCallEvidence>>,
        mut update: impl FnMut(&ExecutionCondition) -> ExecutionCondition,
    ) {
        for values in evaluated {
            values.update_values(|_, value| *value = update(value));
        }

        entries.update_values(|_, entry| {
            if entry
                .conditions()
                .any(|value| !std::ptr::eq(update(value).kind(), value.kind()))
            {
                *entry = std::sync::Arc::new(
                    entry
                        .try_map_conditions(|value| Ok::<_, std::convert::Infallible>(update(value)))
                        .expect("updating carried frame records is infallible"),
                );
            }
        });
    }

    /// Replace the actual shared frame record, without searching by a reconstructed owner key.
    pub(in crate::analysis) fn replace_deferred_value(
        &mut self,
        frame: &std::sync::Arc<crate::execution_guarantees::ExecutionDeferredValue>,
        replacement: Option<std::sync::Arc<crate::execution_guarantees::ExecutionDeferredValue>>,
    ) {
        self.update_stored_values(ExecutionCondition::mapping_frames(
            |_| true,
            |original, mapped| {
                if std::sync::Arc::ptr_eq(original, frame) {
                    replacement.clone()
                } else {
                    Some(std::sync::Arc::clone(mapped))
                }
            },
        ));
    }

    /// Update admitted snapshots only when the transition invalidates their captured context.
    pub(in crate::analysis::guarantee) fn update_entry_snapshots<Prepared>(
        &mut self,
        prepare: impl Fn(&crate::ExecutionCallEvidence) -> Option<Prepared>,
        mut change: impl FnMut(&mut crate::ExecutionCallEvidence, Prepared),
    ) {
        use std::sync::Arc;

        let mut entries = hashbrown::HashMap::new();

        let mut update = |entry: &Arc<crate::ExecutionCallEvidence>| {
            entries
                .entry(Arc::as_ptr(entry))
                .or_insert_with(|| {
                    let replacement = prepare(entry).map(|prepared| {
                        let mut replacement = entry.as_ref().clone();

                        change(&mut replacement, prepared);

                        Arc::new(replacement)
                    });

                    // Keep the original alive while its address identifies this entry.
                    (Arc::clone(entry), replacement)
                })
                .1
                .clone()
        };

        self.entries.update_values(|_, entry| {
            if let Some(replacement) = update(entry) {
                *entry = replacement;
            }
        });

        self.update_stored_values(ExecutionCondition::mapping_frames(
            |_| true,
            |_, frame| {
                let mut updated = None;

                for (source, producer) in &frame.producers {
                    let Some(entry) = update(&producer.entry) else {
                        continue;
                    };

                    let updated = updated.get_or_insert_with(|| frame.as_ref().clone());

                    updated
                        .producers
                        .get_mut(source)
                        .expect("a copied frame retains its selected producer")
                        .entry = entry;
                }

                Some(updated.map_or_else(|| Arc::clone(frame), Arc::new))
            },
        ));
    }

    pub(in crate::analysis::guarantee) fn merge_allocation_owners(&mut self, incoming: &Self) -> bool {
        let mut changed = false;

        // An association restricts existing evidence. An absent association
        // adds no restriction, while conflicting owners deny its use.
        let merged = self
            .allocation_owners
            .differences(&incoming.allocation_owners)
            .into_iter()
            .filter_map(|difference| match difference {
                bray_base::Difference::Left(..) => None,
                bray_base::Difference::Right(condition, owner) => Some((condition.clone(), owner.clone())),
                bray_base::Difference::Both(condition, previous, _) => {
                    (!previous.is_unknown()).then(|| (condition.clone(), ExecutionCondition::unknown()))
                }
            })
            .collect::<Vec<_>>();

        changed |= !merged.is_empty();
        self.allocation_owners.extend(merged);

        changed
    }

    pub(in crate::analysis::guarantee) fn join_values(
        &mut self,
        substitution: &ExecutionSubstitution<'_>,
        keep_owned_results: bool,
    ) {
        if substitution.is_empty() {
            return;
        }

        // The join publishes the assembled current roots after rebinding evidence.
        self.join_frame_values(substitution);

        if substitution.has_changes() {
            self.rename_observations(substitution, keep_owned_results);
        }
    }

    pub(in crate::analysis::guarantee) fn rename_values(&mut self, substitution: &ExecutionSubstitution<'_>) {
        if !substitution.has_changes() {
            return;
        }

        self.rename_observations(substitution, true);

        self.current.update_values(|value| substitution.value(value));
    }

    fn rename_observations(&mut self, substitution: &ExecutionSubstitution<'_>, keep_owned_results: bool) {
        let rename = |value: &ExecutionCondition| substitution.value(value);
        let rename_identity = |value: &ExecutionCondition| substitution.owner(value);

        for facts in [&mut self.assumptions, &mut self.trusted_assumptions] {
            facts.rename(rename);
        }

        crate::execution_guarantees::rename_witnesses(&mut self.witnesses, &rename, &rename_identity);

        rename_allocation_owners(&mut self.allocation_owners, &rename, &rename_identity);

        if keep_owned_results {
            self.owned_results.rename(rename);
        }
    }

    fn join_frame_values(&mut self, substitution: &ExecutionSubstitution<'_>) {
        // Every frame reads the same predecessor values, including when its own slot changes.
        let current = &self.current;

        let current_fact = crate::execution_guarantees::memoize_condition(|condition| {
            !condition.observations().any(|observed| {
                matches!(observed.kind(), crate::ExecutionConditionKind::ScalarValue(_))
                    && observed.selector_name().is_some_and(|name| {
                        // A value that never had a place here belongs to an earlier evaluation.
                        name.initial_place()
                            .and_then(|place| current.live_value(&place))
                            .is_none_or(|value| value.copied_value() != observed)
                    })
            })
        });

        let context = std::cell::LazyCell::new(|| {
            super::super::deferred::selection(self.assumptions.iter().filter(|(condition, _)| current_fact(condition)))
        });

        let update = ExecutionCondition::mapping_frames(
            |_| true,
            |_, frame| {
                let mut joined = frame.as_ref().clone();

                joined.join_values(substitution, &current_fact, &context);

                Some(if joined == **frame {
                    std::sync::Arc::clone(frame)
                } else {
                    std::sync::Arc::new(joined)
                })
            },
        );

        Self::update_evaluated_values([&mut self.expressions, &mut self.pending_results], &mut self.entries, update);
    }
}
