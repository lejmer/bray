use super::super::state::ExecutionState;
use crate::ExecutionCondition;
use crate::execution_guarantees::{RetainedSnapshots, memoize_condition, memoize_observations};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

impl ExecutionState {
    #[cfg(test)]
    pub(in crate::analysis::guarantee) fn invalidate_trusted(&mut self, value: &ExecutionCondition) {
        self.invalidate_trusted_values([value.clone()]);
    }

    pub(in crate::analysis::guarantee) fn invalidate_trusted_values(
        &mut self,
        values: impl IntoIterator<Item = ExecutionCondition>,
    ) {
        self.retire_trusted_values(values, RetainedSnapshots::default());
    }

    pub(in crate::analysis::guarantee) fn retire_trusted_values(
        &mut self,
        values: impl IntoIterator<Item = ExecutionCondition>,
        retained: impl Into<RetainedSnapshots>,
    ) {
        self.retire_values(
            values,
            &crate::execution_guarantees::ObservationSet::default(),
            Some(retained.into()),
            &BTreeSet::new(),
            (bray_symbols::DependencyMutationKind::Retire, &BTreeSet::new()),
            None,
        );
    }

    pub(super) fn retire_values(
        &mut self,
        values: impl IntoIterator<Item = ExecutionCondition>,
        retained_observations: &crate::execution_guarantees::ObservationSet,
        retained_snapshots: Option<RetainedSnapshots>,
        stable_predicates: &BTreeSet<bray_symbols::PredicateDefinitionSymbolId>,
        effect: (bray_symbols::DependencyMutationKind, &BTreeSet<crate::ExecutionPlace>),
        extraction: Option<(bray_bound_tree::BoundExecutionSite, &RetainedSnapshots)>,
    ) {
        let (kind, places) = effect;

        let pending = values.into_iter().collect::<Vec<_>>();

        if pending.is_empty() && places.is_empty() {
            return;
        }

        let changed_contents = retained_snapshots.as_ref().map(|retained| changed_contents(&pending, retained));

        // A spatial fact survives a contents change, but replacing its actual
        // carrier revokes it. Components reached through that carrier are distinct.
        let directly_changed = if stable_predicates.is_empty() {
            BTreeSet::new()
        } else {
            pending.iter().map(|value| value.owner_identity().clone()).collect()
        };

        self.refine_deferred_witnesses();

        let retained_owner = |value: &ExecutionCondition| {
            retained_snapshots.as_ref().map_or_else(
                || retained_observations.contains(value),
                |snapshots| snapshots.retains_owner(value),
            )
        };

        let retained_data = |value: &ExecutionCondition| {
            retained_snapshots.as_ref().map_or_else(
                || retained_observations.preserves(value),
                |snapshots| snapshots.retains_contents(value),
            )
        };

        // A moved child or an independently live referent does not expire with
        // its former container. The actual owner or reached live view and the
        // clause's observed data must both survive.
        let retains_clause = |owner: &ExecutionCondition,
                              condition: &ExecutionCondition,
                              support: &crate::execution_guarantees::ExecutionGuarantee| {
            condition.observes_only(retained_data)
                && retained_snapshots.as_ref().is_some_and(|snapshots| {
                    snapshots.retains_owner(owner)
                        || support.addresses.is_empty()
                            && snapshots.retains_witness_carrier(owner, |referent| {
                                super::super::state::observes_carried_referent(condition, referent)
                            })
                })
        };

        let invalidated = self.retired_owners(pending, kind, retained_snapshots.is_some(), &retained_owner);

        let invalidated_observations = invalidated
            .iter()
            .cloned()
            .collect::<crate::execution_guarantees::ObservationSet>();

        let invalidated_owners = invalidated
            .iter()
            .filter_map(ExecutionCondition::ownership_identity)
            .collect::<BTreeSet<_>>();

        let retired_names = retired_input_names(kind, &invalidated_owners);

        let retired_owner = |value: &ExecutionCondition| {
            if retained_snapshots.is_some() {
                value
                    .ownership_identity()
                    .is_some_and(|owner| invalidated_owners.contains(&owner))
            } else {
                invalidated_observations.contains(value)
            }
        };

        let observes = memoize_observations(|observed| invalidated_observations.overlaps(observed), &retained_data);

        let changed_names = places.iter().map(crate::ValueName::initial).collect::<BTreeSet<_>>();

        // A stored copy can retain data after its source stops selecting a frame.
        let observes_changed_selector = memoize_observations(
            |observed| observed.selector_name().is_some_and(|name| name.overlaps_any(&changed_names)),
            |_| false,
        );

        let observes_selection = |condition: &ExecutionCondition| {
            observes(condition) || !places.is_empty() && observes_changed_selector(condition)
        };

        let borrowed_slot_changed = changed_borrowed_slots(&changed_names, &retained_data);

        let preserved_observation = memoize_observations(|value| retained_observations.preserves(value), |_| false);
        let queries = memoize_condition(|_| std::sync::Arc::new(RetirementQueries::default()));

        let borrowed_changed = |condition: &ExecutionCondition, memo: &RetirementQueries| {
            *memo.borrowed.get_or_init(|| {
                condition.observes_live_where(
                    |value| observes(value) || changed_contents.as_ref().is_some_and(|changed| changed(value)),
                    retained_data,
                ) || borrowed_slot_changed(condition)
            })
        };

        let retained_contents = |condition: &ExecutionCondition, memo: &RetirementQueries| {
            *memo.contents.get_or_init(|| {
                kind.is_write()
                    && !borrowed_slot_changed(condition)
                    && condition.observes_only(|value| retained_observations.preserves(value))
                    && preserved_observation(condition)
            })
        };

        let stable = |condition: &ExecutionCondition, memo: &RetirementQueries| {
            let predicate = match condition.kind() {
                crate::ExecutionConditionKind::Trusted(value) => value.as_ref(),
                _ => condition,
            };

            // Spatial facts describe the captured pointer value and its allocation, not
            // the slot that supplied that value. Contents writes neither free nor resize
            // allocations. A changed slot receives a new observation below its caller.
            matches!(predicate.kind(), crate::ExecutionConditionKind::Predicate(symbol, _, _) if stable_predicates.contains(symbol))
                || retained_contents(condition, memo)
        };

        // A surviving carrier keeps facts about immutable captured contents after
        // their former container ends. Borrowed observations and physical bounds
        // still expire. Writes also invalidate affected by-value observations.
        let revokes = |condition: &ExecutionCondition, memo: &RetirementQueries| {
            *memo
                .revoked
                .get_or_init(|| (observes(condition) || borrowed_changed(condition, memo)) && !stable(condition, memo))
        };

        let revokes_guarantee = |condition: &ExecutionCondition, memo: &RetirementQueries| {
            revokes(condition, memo) && (kind.is_write() || borrowed_changed(condition, memo))
        };

        let availability_expired = memoize_observations(
            |observed| {
                matches!(observed.kind(), crate::ExecutionConditionKind::InitializedSnapshot(_, _, owner)
                if retired_owner(owner) && !retained_owner(owner))
            },
            |_| kind.is_write(),
        );

        retain_ordinary_facts(&mut self.assumptions, &self.proofs, &availability_expired, |condition| {
            let memo = queries(condition);

            // Most facts observe nothing that changed. Ask that before the retention proof.
            !borrowed_changed(condition, &memo) || retained_contents(condition, &memo)
        });

        let mut retired_conditions = BTreeSet::new();

        self.witnesses.retain(|carrier, witness| {
            let retired = retired_owner(carrier) && !retained_owner(carrier);

            witness.retain_conditions(|condition, guarantee| {
                let memo = &queries(condition);
                let retained_clause = retains_clause(carrier, condition, guarantee);

                let address_expired = !retired_names.is_empty()
                    && guarantee
                        .addresses
                        .values()
                        .flatten()
                        .map(crate::ValueName::initial)
                        .any(|owner| retired_names.iter().any(|expired| expired.contains(&owner)));

                // Explicitly preserved components still belong to this live
                // carrier. Only replacement or retirement can end their owner.
                let loses_owner = retired
                    && !retained_contents(condition, memo)
                    && (directly_changed.contains(carrier.owner_identity()) || !stable(condition, memo))
                    && !retained_clause;

                let expired = loses_owner
                    || revokes_guarantee(condition, memo) && !retained_clause
                    || address_expired
                    || availability_expired(condition);

                if expired {
                    condition.clone().assume(true, &mut retired_conditions);
                }

                !expired
            });

            if !kind.is_write()
                && retired
                && witness.conditions.is_empty()
                && !witness.dependencies.is_empty()
                && (stable_predicates.is_empty() || directly_changed.contains(carrier.owner_identity()))
            {
                std::sync::Arc::make_mut(witness).dependencies.clear();
            }

            !witness.conditions.is_empty() || !witness.dependencies.is_empty()
        });

        self.retire_trusted_facts(&mut retired_conditions, |condition| {
            revokes_guarantee(condition, &queries(condition))
        });

        self.allocation_owners.retain(|condition, owner| {
            (!revokes_guarantee(condition, &queries(condition))
                || retained_owner(owner) && condition.observes_only(retained_data))
                && !invalidated.contains(owner)
        });

        self.retire_entry_context(
            &|condition| revokes(condition, &queries(condition)),
            &retired_conditions,
            &|owner, _| retired_owner(owner) && !retained_owner(owner),
            &retains_clause,
            extraction,
        );

        self.retire_selected_frames(&invalidated, &observes_selection);
    }

    /// Drop the trusted facts that a retirement revokes or whose witness clauses it retired, unless a live witness
    /// still establishes them. `retired` keeps only the facts that no live witness establishes.
    fn retire_trusted_facts(
        &mut self,
        retired: &mut BTreeSet<(ExecutionCondition, bool)>,
        revokes: impl Fn(&ExecutionCondition) -> bool,
    ) {
        // Another live carrier may independently establish the same condition.
        self.exclude_live_witnesses(retired);

        let mut witnessed = BTreeSet::new();

        for condition in self.live_witness_conditions() {
            condition.clone().assume(true, &mut witnessed);
        }

        self.trusted_assumptions
            .retain(|fact| (!revokes(&fact.0) || witnessed.contains(fact)) && !retired.contains(fact));
    }

    fn retire_selected_frames(
        &mut self,
        invalidated: &BTreeSet<ExecutionCondition>,
        observes_selection: &impl Fn(&ExecutionCondition) -> bool,
    ) {
        // Another iteration can already own a different frame from this evaluation
        // site. Retire the actual inactive frame whose owner the change reached.
        let retired_frames = invalidated
            .iter()
            .filter(|value| !value.is_reference())
            .filter_map(ExecutionCondition::deferred_value)
            .filter(|frame| frame.producers.values().all(|candidate| candidate.entry.pending_execution))
            .map(Arc::as_ptr)
            .collect::<HashSet<_>>();

        self.update_stored_values(ExecutionCondition::mapping_frames(
            |value| {
                value
                    .deferred_value()
                    .is_none_or(|frame| !retired_frames.contains(&Arc::as_ptr(frame)))
            },
            |_, frame| Some(frame.retire_selection(observes_selection)),
        ));
    }

    fn retired_owners(
        &self,
        mut pending: Vec<ExecutionCondition>,
        kind: bray_symbols::DependencyMutationKind,
        select_descendants: bool,
        retained_owner: &impl Fn(&ExecutionCondition) -> bool,
    ) -> BTreeSet<ExecutionCondition> {
        if select_descendants {
            // A retained aggregate must not hide recorded children of its old
            // actual components, including fields with independent identities.
            let mut components = pending.clone();
            let mut owners = BTreeSet::new();

            while let Some(value) = components.pop() {
                if owners.insert(value.clone()) {
                    components.extend(value.owned_components().cloned());
                }
            }

            pending.extend(
                self.witnesses
                    .keys()
                    .filter(|carrier| owners.iter().any(|owner| carrier.is_owned_projection_of(owner)))
                    .cloned(),
            );
        }

        let (dependents, input_dependents) = if kind.is_write() {
            Default::default()
        } else {
            self.retirement_dependents()
        };

        let mut visited = BTreeSet::new();
        let mut invalidated = BTreeSet::new();

        while let Some(value) = pending.pop() {
            // A write changes storage observations, not an independently held constant.
            if kind.is_write()
                && matches!(
                    value.kind(),
                    crate::ExecutionConditionKind::Literal(_)
                        | crate::ExecutionConditionKind::Boolean(_)
                        | crate::ExecutionConditionKind::Variant(_)
                )
                || !select_descendants && retained_owner(&value)
                || !visited.insert(value.clone())
            {
                continue;
            }

            pending.extend(value.owned_components().cloned());

            if select_descendants && value.ownership_identity().is_none() {
                continue;
            }

            if value.owner_identity() != &value
                && (!select_descendants
                    || value.ownership_identity().map(|(role, _)| role)
                        == value.owner_identity().ownership_identity().map(|(role, _)| role))
            {
                pending.push(value.owner_identity().clone());
            }

            if retained_owner(&value) {
                continue;
            }

            invalidated.insert(value.clone());

            if let crate::ExecutionConditionKind::Input(name) = value.kind() {
                if input_dependents.is_empty() {
                    continue;
                }

                for length in 0..name.projections.len() {
                    let mut prefix = name.clone();

                    prefix.projections = name.projections[..length].into();

                    if let Some(carriers) = input_dependents.get(&prefix) {
                        pending.extend(carriers.iter().cloned());
                    }
                }

                for (_, carriers) in input_dependents
                    .range(name.clone()..)
                    .take_while(|(observed, _)| name.contains(observed))
                {
                    pending.extend(carriers.iter().cloned());
                }
            } else if let Some(carriers) = dependents.get(&value) {
                pending.extend(carriers.iter().cloned());
            }
        }

        invalidated
    }

    fn retirement_dependents(
        &self,
    ) -> (
        BTreeMap<ExecutionCondition, BTreeSet<ExecutionCondition>>,
        BTreeMap<crate::ValueName, BTreeSet<ExecutionCondition>>,
    ) {
        let mut dependents = BTreeMap::<ExecutionCondition, BTreeSet<ExecutionCondition>>::new();

        let mut input_dependents = BTreeMap::<crate::ValueName, BTreeSet<ExecutionCondition>>::new();

        // Index current dependencies once, then visit only carriers reached by the worklist.
        for (carrier, witness) in &self.witnesses {
            for dependency in witness.dependencies.iter().filter_map(|place| place.value_in(&self.current)) {
                // A support's lifetime is independent of its current owned children.
                let observed = dependency.referent_owner_identity();

                if let crate::ExecutionConditionKind::Input(name) = observed.kind() {
                    input_dependents.entry(name.clone()).or_default().insert(carrier.clone());
                } else {
                    let mut owner = &observed;

                    loop {
                        dependents
                            .entry(owner.owner_identity().clone())
                            .or_default()
                            .insert(carrier.clone());

                        let crate::ExecutionConditionKind::Projection(_, parent) = owner.kind() else {
                            break;
                        };

                        owner = parent;
                    }
                }
            }
        }

        (dependents, input_dependents)
    }
}

/// Lazy answers share one condition lookup within an immutable retirement context.
#[derive(Default)]
struct RetirementQueries {
    borrowed: std::sync::OnceLock<bool>,
    contents: std::sync::OnceLock<bool>,
    revoked: std::sync::OnceLock<bool>,
}

/// Whether a condition observes contents that the retiring values held and the retained snapshots no longer hold.
fn changed_contents<'a>(
    pending: &[ExecutionCondition],
    retained: &'a RetainedSnapshots,
) -> impl Fn(&ExecutionCondition) -> bool + 'a {
    let before = pending.iter().cloned().collect::<RetainedSnapshots>();

    let observations = pending
        .iter()
        .flat_map(|value| value.observations().cloned())
        .collect::<crate::execution_guarantees::ObservationSet>();

    memoize_condition(move |value| observations.overlaps(value) && !before.retains_contents_between(retained, value))
}

/// The input names of retired owners whose address support expires with them.
fn retired_input_names<'a>(
    kind: bray_symbols::DependencyMutationKind,
    owners: &BTreeSet<(crate::execution_guarantees::ExecutionObservationKind, &'a ExecutionCondition)>,
) -> BTreeSet<&'a crate::ValueName> {
    // Address support follows a retired place. Its current contents can
    // hold data from a separately retired owner.
    if kind.is_write() {
        return BTreeSet::new();
    }

    owners
        .iter()
        .filter_map(|(_, owner)| match owner.kind() {
            crate::ExecutionConditionKind::Input(name) => Some(name),
            _ => None,
        })
        .collect()
}

/// Whether an observation borrows a slot whose name changed and whose value is not retained.
fn changed_borrowed_slots<'a>(
    changed_names: &'a BTreeSet<crate::ValueName>,
    retained_data: &'a impl Fn(&ExecutionCondition) -> bool,
) -> impl Fn(&ExecutionCondition) -> bool + 'a {
    memoize_observations(
        |observed| {
            let crate::ExecutionConditionKind::Borrowed(value) = observed.kind() else {
                return false;
            };

            if retained_data(value) {
                return false;
            }

            let owner = value.owner_identity();

            match owner.kind() {
                crate::ExecutionConditionKind::Input(name) => name.overlaps_any(changed_names),
                _ => owner.selector_name().is_some_and(|name| name.overlaps_any(changed_names)),
            }
        },
        retained_data,
    )
}

/// Forget retired availability after discharging its known ordinary consequences.
fn retain_ordinary_facts(
    facts: &mut crate::execution_guarantees::ExecutionAssumptions,
    proofs: &crate::execution_guarantees::ExecutionProofCache,
    expired: impl Fn(&ExecutionCondition) -> bool,
    retained: impl Fn(&ExecutionCondition) -> bool,
) {
    let guards = facts
        .iter()
        .filter(|(condition, _)| !condition.contains_trusted() && expired(condition))
        .flat_map(|(condition, _)| condition.observations())
        .filter(|condition| {
            matches!(condition.kind(), crate::ExecutionConditionKind::InitializedSnapshot(..)) && expired(condition)
        })
        .collect::<BTreeSet<_>>();

    let proof = proofs.ordinary_proof(facts);

    let known = guards
        .into_iter()
        .filter_map(|guard| proof.decide(guard).map(|holds| (guard, ExecutionCondition::boolean(holds))))
        .collect::<Vec<_>>();

    if known.is_empty() {
        facts.retain(|(condition, _)| !expired(condition) && retained(condition));

        return;
    }

    let substitution = crate::execution_guarantees::GuardSubstitution::new(known);
    let mut consequences = crate::execution_guarantees::ExecutionAssumptions::default();

    for (condition, holds) in facts
        .iter()
        .filter(|(condition, _)| !condition.contains_trusted() && expired(condition))
    {
        let condition = substitution.apply(condition);

        if !expired(&condition) && retained(&condition) {
            condition.assume(*holds, &mut consequences);
        }
    }

    facts.retain(|(condition, _)| !expired(condition) && retained(condition));
    facts.extend(consequences);
}

#[cfg(test)]
mod tests {
    use super::ExecutionState;
    use crate::ExecutionCondition;
    use crate::{ExecutionPlace, ValueName};
    use bray_bound_tree::StorageProjection;
    use bray_symbols::SymbolOrdinal;
    use std::collections::BTreeSet;

    #[test]
    fn retiring_one_frame_keeps_a_distinct_frame_from_the_same_site() {
        use crate::analysis::guarantee::deferred::{DeferredInvocation, DeferredValue};
        use crate::test_support::{error_type, expression_unit, push_expression};
        use bray_bound_tree::{BoundErrorExpression, BoundExpression, BoundUnitId};
        use std::sync::Arc;

        let (_, expressions) = expression_unit(BoundUnitId::new(92), |tree, origin| {
            vec![push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            )]
        });

        let expression = expressions[0];
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression));
        let place = ExecutionPlace::slot(0);

        let frame = |captured| {
            owner.clone().with_deferred_value(Arc::new(DeferredValue {
                producers: [(
                    expression.into(),
                    DeferredInvocation {
                        callee: None,
                        transition: None,
                        entry: Arc::new(crate::ExecutionCallEvidence {
                            arguments: [(ValueName::initial(&place), ExecutionCondition::boolean(captured))].into(),
                            pending_execution: true,
                            ..Default::default()
                        }),
                        completed: None,
                        reports: Default::default(),
                        selection: Default::default(),
                    },
                )]
                .into(),
                unknown: None,
            }))
        };

        let retired = frame(false);
        let live = frame(true);
        let mut state = ExecutionState::default();

        state.expressions.insert(expression, retired.clone());
        state.current.insert(place.clone(), live.clone());
        state.retire_trusted_values([retired], BTreeSet::new());

        assert!(state.expressions[&expression].deferred_value().is_none());
        assert_eq!(place.value_in(&state.current), Some(live));
    }

    #[test]
    fn retiring_initialization_keeps_only_independent_known_consequences() {
        use bray_bound_tree::BoundOperator::{LogicalAnd, LogicalNot, LogicalOr};
        use std::sync::Arc;

        let place = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));

        let initialized = ExecutionCondition::new(crate::ExecutionConditionKind::InitializedSnapshot(
            place,
            Arc::new(owner.clone()),
            Arc::new(owner.clone()),
        ));

        let tag = ExecutionCondition::result().matches_variant(bray_symbols::UnionVariantSymbolId::from_symbol_id(
            bray_symbols::SymbolId::new(920),
        ));

        let not = |value| ExecutionCondition::operation(LogicalNot, vec![value]);

        let relation = ExecutionCondition::operation(
            LogicalOr,
            vec![
                ExecutionCondition::operation(LogicalAnd, vec![initialized.clone(), tag.clone()]),
                ExecutionCondition::operation(LogicalAnd, vec![not(initialized.clone()), not(tag.clone())]),
            ],
        );

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

        let trusted =
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::predicate(
                predicate.into(),
                crate::test_support::empty_substitution(predicate.into()),
                vec![ExecutionCondition::result().borrowed()],
            ))));

        for known in [Some(true), Some(false), None] {
            let mut state = ExecutionState::default();

            state.assumptions.insert((
                ExecutionCondition::operation(LogicalOr, vec![not(initialized.clone()), trusted.clone()]),
                true,
            ));

            relation.clone().assume(true, &mut state.assumptions);

            if let Some(known) = known {
                initialized.clone().assume(known, &mut state.assumptions);
            }

            state.invalidate_trusted_values([owner.clone()]);

            assert_eq!(tag.prove_ordinary(&state.assumptions, Some(&state.proofs)), known);

            assert_eq!(
                initialized.prove_ordinary(&state.assumptions, Some(&state.proofs)),
                None,
                "a surviving consequence cannot revive retired initialization"
            );

            assert_ne!(
                trusted.prove_trusted(&state.trusted_assumptions, &state.assumptions),
                Some(true),
                "ordinary guard discharge cannot establish trusted authority"
            );
        }
    }

    #[test]
    fn retirement_revokes_owners_beyond_the_proof_budget() {
        for count in [1, ExecutionCondition::WORK_LIMIT + 1] {
            let owners = (0..count)
                .map(|index| {
                    ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(
                        u32::try_from(index).expect("test owner index fits ordinal"),
                    )))
                })
                .collect::<BTreeSet<_>>();

            let first = owners.first().expect("test has an owner").clone();
            let mut state = ExecutionState::default();

            state.carry_guarantee(first.clone(), first.clone());
            state.trusted_assumptions.insert((first.clone(), true));
            state.retire_trusted_values(owners, BTreeSet::new());

            assert!(
                !state.owns_witness(&first),
                "retirement retained authority with {count} invalidated owners"
            );
        }
    }

    #[test]
    fn retained_parent_identity_does_not_republish_changed_borrowed_data() {
        let root = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let sibling = StorageProjection::TupleElement(SymbolOrdinal::new(1));

        let old = ExecutionCondition::owned_value(
            root.clone(),
            ExecutionCondition::constructed(root.clone(), [(field, ExecutionCondition::boolean(true))].into()),
        );

        let changed = ExecutionCondition::owned_value(
            root.clone(),
            ExecutionCondition::constructed(
                root.clone(),
                [
                    (field, ExecutionCondition::boolean(false)),
                    (sibling, ExecutionCondition::boolean(true)),
                ]
                .into(),
            ),
        );

        let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

        let condition = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(
            ExecutionCondition::predicate(
                symbol.into(),
                crate::test_support::empty_substitution(symbol.into()),
                vec![ExecutionCondition::reference_value(
                    root.clone().project(field).borrowed(),
                    old.clone().project(field),
                )],
            ),
        )));

        for (returned, preserved) in [
            (old.clone(), true),
            (
                old.with_component(
                    &[field],
                    ExecutionCondition::scalar_observation(
                        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(2))),
                        old.clone().project(field),
                    ),
                ),
                true,
            ),
            (
                ExecutionCondition::owned_value(root.clone(), ExecutionCondition::unknown()),
                false,
            ),
            (changed, false),
        ] {
            let mut state = ExecutionState::default();

            state.carry_guarantee(root.clone(), condition.clone());
            condition.clone().assume(true, &mut state.trusted_assumptions);
            state.retire_trusted_values([old.clone()], BTreeSet::from([returned.clone()]));

            assert_eq!(
                condition.prove_trusted(&state.trusted_assumptions, &state.assumptions) == Some(true),
                preserved
            );

            if returned == old || !preserved {
                let stable =
                    crate::execution_guarantees::ObservationSet::from_iter([returned.clone(), returned.borrowed()]);

                assert!(stable.contains(&old), "retaining identity is independent of retaining data");
                assert_eq!(stable.preserves(&old), preserved);
            }
        }
    }

    #[test]
    fn copying_or_retiring_a_loan_does_not_own_or_retire_its_source() {
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));

        for (condition, retained) in [
            (owner.clone(), BTreeSet::new()),
            (
                ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(
                    owner.clone().borrowed(),
                ))),
                BTreeSet::from([owner.clone()]),
            ),
        ] {
            let mut state = ExecutionState::default();

            state.carry_guarantee(owner.clone(), condition.clone());
            state.trusted_assumptions.insert((condition.clone(), true));

            let copied = ExecutionCondition::scalar_observation(owner.clone(), owner.clone());
            let loan = owner.clone().borrowed();

            state.carry_guarantee(loan.clone(), condition.clone());

            assert!(state.owns_witness(&owner));
            assert!(!state.owns_witness(&copied));
            assert!(!state.owns_witness(&loan));

            state.retire_trusted_values([copied, loan.clone()], &retained);

            assert!(
                state.owns_witness(&owner),
                "ending a view cannot retire its independently live source"
            );

            assert!(state.trusted_assumptions.contains(&(condition.clone(), true)));

            let scope = ExecutionPlace::slot(1);

            state.current.insert(
                scope.clone(),
                ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&scope))),
            );

            state.carry_guarantee(loan.clone(), condition.clone());

            std::sync::Arc::make_mut(state.witnesses.get_mut(&loan).expect("the scoped view has its own evidence"))
                .dependencies
                .insert(scope.clone());

            let mut only_view = ExecutionState {
                current: state.current.clone(),
                ..Default::default()
            };

            only_view.witnesses.insert(loan.clone(), state.witnesses[&loan].clone());
            only_view.trusted_assumptions.insert((condition.clone(), true));

            let support = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&scope)));
            let child = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(2)));

            for (retired, survives) in [(child.clone(), true), (support.clone(), false)] {
                let mut nested = only_view.clone();

                nested.current.insert(
                    scope.clone(),
                    ExecutionCondition::constructed(
                        support.clone(),
                        [(StorageProjection::TupleElement(SymbolOrdinal::new(0)), child.clone())].into(),
                    ),
                );

                nested.retire_trusted_values([retired], BTreeSet::new());

                assert_eq!(
                    nested.trusted_assumptions.contains(&(condition.clone(), true)),
                    survives,
                    "retiring a contained value differs from ending the support's lifetime"
                );
            }

            only_view.invalidate_trusted_roots(&BTreeSet::from([scope.root.clone()]));

            assert!(
                !only_view.trusted_assumptions.contains(&(condition.clone(), true)),
                "an expired sole view cannot retain evidence"
            );

            state.invalidate_trusted_roots(&BTreeSet::from([scope.root]));

            assert!(!state.witnesses.contains_key(&loan));
            assert!(state.owns_witness(&owner), "view expiry preserves independent authority");
            assert!(state.trusted_assumptions.contains(&(condition.clone(), true)));

            state.invalidate_trusted(&owner);

            assert!(
                !state.trusted_assumptions.contains(&(condition, true)),
                "retiring the actual owner revokes its evidence"
            );
        }
    }

    #[test]
    fn constructor_fields_retain_actual_owned_temporaries() {
        use crate::test_support::{error_type, expression_unit, push_expression};
        use bray_bound_tree::{BoundErrorExpression, BoundExpression, BoundUnitId};

        let unit = BoundUnitId::new(41);

        let (_, expressions) = expression_unit(unit, |tree, origin| {
            (0..2)
                .map(|_| push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, error_type()))))
                .collect::<Vec<_>>()
        });

        let result = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0]));
        let child = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[1]));
        let field = StorageProjection::ElementFromStart(SymbolOrdinal::new(0));
        let mut state = ExecutionState::default();

        state.carry_guarantee(child.clone(), child.clone());
        state.trusted_assumptions.insert((child.clone(), true));

        let aggregate = ExecutionCondition::constructed(result, [(field, child)].into());

        assert!(state.owns_witness(&aggregate));
        assert!(state.owns_witness(&aggregate.project(field)));
    }

    #[test]
    fn retained_aggregate_identity_does_not_retain_its_replaced_child() {
        let root = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let left = root.clone().project(field);
        let right = root.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(1)));
        let replacement = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));
        let mut state = ExecutionState::default();

        for value in [&root, &left, &right] {
            state.carry_guarantee(value.clone(), value.clone());
            state.trusted_assumptions.insert((value.clone(), true));
        }

        let mut unchanged = state.clone();

        unchanged.retire_trusted_values([root.clone()], BTreeSet::from([root.clone()]));

        assert_eq!(unchanged.witnesses, state.witnesses);
        assert_eq!(unchanged.trusted_assumptions, state.trusted_assumptions);

        let retained = ExecutionCondition::owned_value(
            root.clone(),
            ExecutionCondition::constructed(
                root.clone(),
                [(StorageProjection::TupleElement(SymbolOrdinal::new(0)), replacement)].into(),
            ),
        );

        state.retire_trusted_values([root.clone()], BTreeSet::from([retained]));

        assert_eq!(
            state.witnesses.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([root.clone(), right.clone()])
        );

        assert_eq!(state.trusted_assumptions, [(root, true), (right, true)].into());
        assert!(!state.witnesses.contains_key(&left));
    }

    #[test]
    fn retained_owner_and_retained_projected_contents_are_distinct() {
        let root = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let child = root.clone().project(field);
        let before = ExecutionCondition::owned_value(child.clone(), ExecutionCondition::boolean(true));
        let after = ExecutionCondition::owned_value(child, ExecutionCondition::boolean(false));

        let retained =
            crate::execution_guarantees::RetainedSnapshots::from(BTreeSet::from([ExecutionCondition::constructed(
                root.clone(),
                [(StorageProjection::TupleElement(SymbolOrdinal::new(0)), after.clone())].into(),
            )]));

        assert!(retained.retains_owner(&root));
        assert!(retained.retains_owner(&before));
        assert!(!retained.retains_contents(&before));

        let mut prior = crate::execution_guarantees::RetainedSnapshots::from(BTreeSet::from([before.clone()]));

        assert!(!prior.retains_owner(&root));
        assert!(!prior.retains_contents(&after));

        {
            let unchanged = crate::execution_guarantees::memoize_condition(|value| {
                prior.retains_contents_between(&retained, value)
            });

            let same = crate::execution_guarantees::memoize_condition(|value| {
                retained.retains_contents_between(&retained, value)
            });

            for _ in 0..2 {
                assert!(retained.retains_owner(&before));
                assert!(!retained.retains_contents(&before));
                assert!(retained.retains_contents(&after));
                assert!(!unchanged(&before), "owner retention cannot preserve overwritten data");
                assert!(same(&after), "a different predecessor has its own scoped answer");
            }
        }

        prior.insert(root.clone());
        prior.insert(after.clone());

        assert!(prior.retains_owner(&root));
        assert!(prior.retains_contents(&after));

        let mut stable = crate::execution_guarantees::ObservationSet::from_iter(retained.clone());

        for _ in 0..2 {
            assert!(!stable.preserves(&before), "same owner cannot revive overwritten contents");
            assert!(stable.preserves(&after));
        }

        stable.insert(before.clone());

        assert!(
            stable.preserves(&before),
            "a newly retained snapshot invalidates the earlier negative query"
        );

        let borrowed = root.borrowed();

        assert!(!stable.contains(&borrowed));

        stable.insert(borrowed.clone());

        assert!(stable.contains(&borrowed));
    }
}
