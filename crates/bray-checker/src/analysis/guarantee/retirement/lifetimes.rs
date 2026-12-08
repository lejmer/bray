use super::super::state::ExecutionState;
use crate::ExecutionCondition;
use crate::execution_guarantees::{RetainedSnapshots, memoize_condition, memoize_observations};
use std::collections::{BTreeMap, BTreeSet};

impl ExecutionState {
    pub(in crate::analysis::guarantee) fn preserved_allocation_clauses(
        &self,
        stable_values: &crate::execution_guarantees::ObservationSet,
        stable_owners: &RetainedSnapshots,
        spatial_arguments: impl Fn(bray_symbols::PredicateDefinitionSymbolId) -> Option<&'static [usize]>,
    ) -> BTreeSet<ExecutionCondition> {
        use crate::ExecutionConditionKind as Condition;

        let mut clauses = BTreeSet::new();

        if !stable_values.has_allocation_addresses() {
            return clauses;
        }

        let stable = |value: &ExecutionCondition| value.observes_only(|part| stable_values.preserves(part));
        let mut backed = BTreeMap::<_, BTreeSet<_>>::new();

        for (condition, owner) in &self.allocation_owners {
            let Condition::Predicate(_, _, arguments) = condition.kind() else {
                unreachable!("allocation ownership records the actual allocation predicate");
            };

            let [address, bytes, align] = arguments.as_ref() else {
                unreachable!("allocation ownership records its address, size, and alignment");
            };

            if stable_owners.retains_owner(owner)
                && stable_values.retains_allocation_address(address)
                && stable(bytes)
                && stable(align)
            {
                clauses.insert(condition.clone());
                backed.entry(owner).or_default().insert(address.descriptor_identity());
            }
        }

        for (owner, addresses) in backed {
            let Some(witness) = self.witnesses.get(owner) else {
                continue;
            };

            // Keep established address permissions carried by this allocation owner.
            // A live backing supplies no permission by itself.
            for observation in witness.conditions.keys().flat_map(ExecutionCondition::observations) {
                let Condition::Trusted(predicate) = observation.kind() else {
                    continue;
                };

                let Condition::Predicate(symbol, _, arguments) = predicate.kind() else {
                    continue;
                };

                let Some(pointers) = spatial_arguments(*symbol) else {
                    continue;
                };

                if arguments.iter().enumerate().all(|(index, value)| {
                    if pointers.contains(&index) {
                        addresses.contains(value.descriptor_identity())
                    } else {
                        stable(value)
                    }
                }) {
                    clauses.insert(predicate.as_ref().clone());
                }
            }
        }

        clauses
    }

    pub(in crate::analysis::guarantee) fn invalidate_referents(
        &mut self,
        values: &[ExecutionCondition],
        address_slots: &BTreeSet<ExecutionCondition>,
        stable_predicates: &BTreeSet<bray_symbols::PredicateDefinitionSymbolId>,
        preserved: &BTreeSet<ExecutionCondition>,
        stable_values: &crate::execution_guarantees::ObservationSet,
        extraction: Option<(bray_bound_tree::BoundExecutionSite, &RetainedSnapshots)>,
    ) {
        if values.is_empty() {
            return;
        }

        let mut referents = crate::execution_guarantees::ObservationSet::default();

        for value in values {
            referents.insert(value.clone());
        }

        let stable_contents = |value: &ExecutionCondition| {
            // Stable address bits do not certify unchanged pointee contents.
            stable_values.preserves(value)
                && (matches!(value.kind(), crate::ExecutionConditionKind::Borrowed(_))
                    || !address_slots.contains(value.owner_identity()))
        };

        let observes_only_stable = memoize_condition(|condition| condition.observes_only(stable_contents));

        let affected_referent = memoize_observations(
            |observation| referents.overlaps(observation),
            |observation| {
                // A borrow of an address slot observes the descriptor itself.
                // Pointee mutation still revokes claims on the unborrowed address.
                matches!(observation.kind(), crate::ExecutionConditionKind::Borrowed(value)
                if address_slots.contains(value.owner_identity()))
            },
        );

        // A referent write changes observations through borrows and callable or
        // predicate contracts. A by-value guard, including a nullable tag, still
        // describes the same live owner. Physical replacement retires its observations separately.
        let affected_observation = memoize_observations(
            |observation| {
                matches!(
                    observation.kind(),
                    crate::ExecutionConditionKind::Borrowed(_)
                        | crate::ExecutionConditionKind::Predicate(_, _, _)
                        | crate::ExecutionConditionKind::Call(_, _, _, _, _)
                ) && affected_referent(observation)
                    && !observes_only_stable(observation)
            },
            |observation| {
                preserved.contains(observation)
                    || matches!(observation.kind(), crate::ExecutionConditionKind::Predicate(symbol, _, _) if stable_predicates.contains(symbol))
            },
        );

        let revokes_observation =
            |condition: &ExecutionCondition| affected_observation(condition) && !observes_only_stable(condition);

        self.assumptions.retain(|(condition, _)| !revokes_observation(condition));

        self.trusted_assumptions
            .retain(|(condition, _)| !revokes_observation(condition));

        self.witnesses.retain(|_, witness| {
            witness.retain_conditions(|condition, _| !revokes_observation(condition));

            !witness.conditions.is_empty() || !witness.dependencies.is_empty()
        });

        self.allocation_owners.retain(|condition, _| !revokes_observation(condition));

        self.retire_entry_context(
            &revokes_observation,
            &BTreeSet::new(),
            &|_, _| false,
            &|_, _, _| false,
            extraction,
        );
    }

    pub(in crate::analysis::guarantee) fn invalidate_contents(
        &mut self,
        places: &BTreeSet<crate::ExecutionPlace>,
        values: impl IntoIterator<Item = ExecutionCondition>,
        stable_predicates: &BTreeSet<bray_symbols::PredicateDefinitionSymbolId>,
        stable_values: &crate::execution_guarantees::ObservationSet,
        extraction: Option<(bray_bound_tree::BoundExecutionSite, &RetainedSnapshots)>,
    ) {
        // Writes revoke observed contents. A live carrier's lifetime dependencies
        // are retired only when the physical owner or capability ends.
        self.retire_values(
            values,
            stable_values,
            None,
            stable_predicates,
            (bray_symbols::DependencyMutationKind::Write, places),
            extraction,
        );
    }

    /// A storage lifetime that ends at its last use leaves no initialization to
    /// observe. Facts that distinguish paths by that storage's availability
    /// keep only their consequences for live values.
    /// Without this, every later merge would describe the storage again.
    pub(in crate::analysis) fn end_storage_lifetime(&mut self, identity: bray_bound_tree::StorageIdentityId) {
        self.current.clear_planned_root(&crate::ExecutionPlace {
            root: crate::PlaceRoot::Storage(identity),
            projections: [].into(),
        });

        let ended_snapshot = |observed: &ExecutionCondition| {
            matches!(
                observed.kind(),
                crate::ExecutionConditionKind::InitializedSnapshot(place, _, _)
                    if place.root == crate::execution_guarantees::PlaceRoot::Storage(identity)
            )
        };

        let ended = |condition: &ExecutionCondition| condition.observations().any(ended_snapshot);

        if !self
            .assumptions
            .iter()
            .chain(self.assumptions.bounds())
            .any(|(condition, _)| ended(condition))
        {
            return;
        }

        // A proven availability keeps its exact consequences.
        let proof = self.proofs.ordinary_proof(&self.assumptions);

        let known = self
            .assumptions
            .iter()
            .filter(|(condition, _)| ended(condition))
            .flat_map(|(condition, _)| condition.observations())
            .filter(|observed| ended_snapshot(observed))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|guard| proof.decide(guard).map(|holds| (guard, ExecutionCondition::boolean(holds))))
            .collect::<Vec<_>>();

        let substitution = (!known.is_empty()).then(|| crate::execution_guarantees::GuardSubstitution::new(known));
        let mut consequences = crate::execution_guarantees::ExecutionAssumptions::default();

        for (condition, holds) in self.assumptions.iter().filter(|(condition, _)| ended(condition)) {
            let condition = substitution
                .as_ref()
                .map_or_else(|| condition.clone(), |substitution| substitution.apply(condition));

            let condition = if *holds {
                condition
            } else {
                ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![condition])
            };

            // The remaining availability can hold either way. Weakening every
            // occurrence keeps what all of its alternatives establish.
            let weakened = weaken_observations(&condition, true, &ended);

            if !matches!(
                weakened.kind(),
                crate::ExecutionConditionKind::Boolean(true) | crate::ExecutionConditionKind::Unknown
            ) {
                weakened.assume(true, &mut consequences);
            }
        }

        self.assumptions.retain(|(condition, _)| !ended(condition));
        self.assumptions.extend(consequences);
    }
}

/// Replaces each Boolean operand that `affected` reaches with the value that
/// weakens the whole condition in its polarity.
fn weaken_observations(
    condition: &ExecutionCondition,
    positive: bool,
    affected: &impl Fn(&ExecutionCondition) -> bool,
) -> ExecutionCondition {
    use bray_bound_tree::BoundOperator;

    if !affected(condition) {
        return condition.clone();
    }

    match condition.kind() {
        crate::ExecutionConditionKind::Operation(
            operator @ (BoundOperator::LogicalAnd | BoundOperator::LogicalOr),
            operands,
        ) => ExecutionCondition::operation(
            *operator,
            operands
                .iter()
                .map(|operand| weaken_observations(operand, positive, affected))
                .collect(),
        ),
        crate::ExecutionConditionKind::Operation(BoundOperator::LogicalNot, operands) if operands.len() == 1 => {
            ExecutionCondition::operation(
                BoundOperator::LogicalNot,
                vec![weaken_observations(&operands[0], !positive, affected)],
            )
        }
        _ => ExecutionCondition::boolean(positive),
    }
}

#[cfg(test)]
mod tests {
    use super::ExecutionState;
    use crate::ExecutionCondition;
    use crate::{ExecutionPlace, ValueName};
    use bray_bound_tree::StorageProjection;
    use bray_symbols::SymbolOrdinal;

    #[test]
    fn writing_a_loop_slot_retires_its_scalar_selector_without_retiring_captures() {
        use crate::analysis::guarantee::deferred::{DeferredInvocation, DeferredValue};
        use crate::test_support::{error_type, expression_unit, push_expression};
        use bray_bound_tree::{BoundErrorExpression, BoundExpression, BoundUnitId};
        use std::sync::Arc;

        let (_, expressions) = expression_unit(BoundUnitId::new(91), |tree, origin| {
            vec![push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            )]
        });

        let place = ExecutionPlace::slot(0);
        let join = crate::ExecutionJoinSite::Block(BoundUnitId::new(91), 6);

        let selector = ExecutionCondition::opaque_scalar(ExecutionCondition::new(
            crate::ExecutionConditionKind::Joined(join, place.clone()),
        ));

        let unrelated = ExecutionCondition::opaque_scalar(ExecutionCondition::new(
            crate::ExecutionConditionKind::Joined(join, ExecutionPlace::slot(1)),
        ));

        let captured = ExecutionCondition::opaque_scalar(ExecutionCondition::new(
            crate::ExecutionConditionKind::Expression(expressions[0]),
        ));

        let mut state = ExecutionState::default();

        state.current.insert(
            ExecutionPlace::slot(2),
            ExecutionCondition::result().with_deferred_value(Arc::new(DeferredValue {
                producers: [(
                    expressions[0].into(),
                    DeferredInvocation {
                        callee: None,
                        transition: None,
                        entry: Arc::new(crate::ExecutionCallEvidence {
                            outputs: Default::default(),
                            arguments: [(ValueName::argument(SymbolOrdinal::new(0)), captured.clone())].into(),
                            assumptions: [(captured.clone(), true)].into(),
                            ..Default::default()
                        }),
                        completed: None,
                        reports: Default::default(),
                        selection: Default::default(),
                    },
                )]
                .into(),
                unknown: Some(DeferredInvocation {
                    callee: None,
                    transition: None,
                    entry: (),
                    completed: None,
                    reports: Default::default(),
                    selection: [
                        (selector.clone(), true),
                        (unrelated.clone(), false),
                        (captured.clone(), true),
                    ]
                    .into(),
                }),
            })),
        );

        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let sibling = StorageProjection::TupleElement(SymbolOrdinal::new(1));

        let root = ExecutionCondition::post_state(
            bray_bound_tree::StorageMutation::Operation(expressions[0].into()),
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place))),
        );

        let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

        let claim = |projection| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::predicate(
                symbol.into(),
                crate::test_support::empty_substitution(symbol.into()),
                vec![root.clone().project(projection).borrowed()],
            ))))
        };

        let field_claim = claim(field);
        let sibling_claim = claim(sibling);

        field_claim.clone().assume(true, &mut state.trusted_assumptions);
        sibling_claim.clone().assume(true, &mut state.trusted_assumptions);

        state.invalidate_contents(
            &[place.clone().component(field)].into(),
            [],
            &Default::default(),
            &Default::default(),
            None,
        );

        assert_ne!(
            field_claim.prove_trusted(&state.trusted_assumptions, &state.assumptions),
            Some(true)
        );

        assert_eq!(
            sibling_claim.prove_trusted(&state.trusted_assumptions, &state.assumptions),
            Some(true)
        );

        let mut retained_data = crate::execution_guarantees::ObservationSet::default();

        retained_data.preserve_copied_data([selector.clone()]);
        state.invalidate_contents(&[place].into(), [], &Default::default(), &retained_data, None);

        let value = state.current.live_value(&ExecutionPlace::slot(2)).expect("test value is live");
        let frame = value.deferred_value().expect("test value is a deferred frame");

        let selection = &frame
            .unknown
            .as_ref()
            .expect("test frame retains an unknown selection")
            .selection;

        assert!(!selection.contains(&(selector, true)));
        assert!(selection.contains(&(unrelated, false)));
        assert!(selection.contains(&(captured, true)));

        let entry = &frame.producers[&expressions[0].into()].entry;

        assert!(!entry.assumptions.is_empty());
    }

    #[test]
    fn ending_a_storage_lifetime_keeps_only_live_consequences_of_its_availability() {
        use bray_bound_tree::{BoundOperator, BoundUnitId};
        use std::sync::Arc;

        let identity = bray_bound_tree::testing::storage_identity_id(BoundUnitId::new(93), 0);

        let initialized = ExecutionCondition::new(crate::ExecutionConditionKind::InitializedSnapshot(
            ExecutionPlace {
                root: crate::execution_guarantees::PlaceRoot::Storage(identity),
                projections: Arc::new([]),
            },
            Arc::new(ExecutionCondition::boolean(true)),
            Arc::new(ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(
                9,
            )))),
        ));

        let live = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(ordinal)));

        let not = |condition: &ExecutionCondition| {
            ExecutionCondition::operation(BoundOperator::LogicalNot, vec![condition.clone()])
        };

        let and = |left: ExecutionCondition, right| {
            ExecutionCondition::operation(BoundOperator::LogicalAnd, vec![left, right])
        };

        let mentions = |state: &ExecutionState| {
            state
                .assumptions
                .iter()
                .any(|(condition, _)| condition.observations().any(|observed| observed == &initialized))
        };

        // Path history that distinguishes paths by the ended storage's availability.
        let mut state = ExecutionState::default();

        ExecutionCondition::operation(
            BoundOperator::LogicalOr,
            vec![
                and(initialized.clone(), live(0)),
                and(not(&initialized), live(1)),
            ],
        )
        .assume(true, &mut state.assumptions);

        live(2).assume(true, &mut state.assumptions);
        state.end_storage_lifetime(identity);

        assert!(!mentions(&state), "the ended storage's availability is no longer observable");
        assert_eq!(live(2).prove_ordinary(&state.assumptions, Some(&state.proofs)), Some(true));

        let either = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![live(0), live(1)]);

        assert_eq!(
            either.prove_ordinary(&state.assumptions, Some(&state.proofs)),
            Some(true),
            "each path still establishes its own live fact"
        );

        // Merges have nothing left to describe.
        let place = ExecutionPlace {
            root: crate::execution_guarantees::PlaceRoot::Storage(identity),
            projections: Arc::new([]),
        };

        let mut state = ExecutionState {
            current: super::super::super::current::CurrentValues::with_planned_places(
                Arc::default(),
                Arc::new([place.clone()].into()),
            ),
            ..Default::default()
        };

        state.assign(place.clone(), live(5));
        state.end_storage_lifetime(identity);

        assert_eq!(state.current.keys().next(), None);

        // Both paths establish the same live fact.
        let mut state = ExecutionState::default();

        ExecutionCondition::operation(
            BoundOperator::LogicalOr,
            vec![
                and(initialized.clone(), live(4)),
                and(not(&initialized), live(4)),
            ],
        )
        .assume(true, &mut state.assumptions);

        state.end_storage_lifetime(identity);

        assert!(!mentions(&state));
        assert_eq!(live(4).prove_ordinary(&state.assumptions, Some(&state.proofs)), Some(true));

        // A known availability keeps its consequence for a live value.
        let mut state = ExecutionState::default();

        initialized.clone().assume(true, &mut state.assumptions);

        ExecutionCondition::operation(BoundOperator::LogicalOr, vec![not(&initialized), live(3)])
            .assume(true, &mut state.assumptions);

        state.end_storage_lifetime(identity);

        assert!(!mentions(&state));
        assert_eq!(live(3).prove_ordinary(&state.assumptions, Some(&state.proofs)), Some(true));
    }

    #[test]
    fn ending_a_storage_lifetime_drops_a_size_bound_over_it() {
        use bray_bound_tree::{BoundOperator, BoundUnitId};
        use std::sync::Arc;

        let identity = bray_bound_tree::testing::storage_identity_id(BoundUnitId::new(93), 0);

        let initialized = ExecutionCondition::new(crate::ExecutionConditionKind::InitializedSnapshot(
            ExecutionPlace {
                root: crate::execution_guarantees::PlaceRoot::Storage(identity),
                projections: Arc::new([]),
            },
            Arc::new(ExecutionCondition::boolean(true)),
            Arc::new(ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(
                9,
            )))),
        ));

        let live = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));
        let ended = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![initialized, live.clone()]);
        let mut state = ExecutionState::default();

        // No premise mentions the ended storage, only a bound does.
        state.assumptions.insert_bound(ended);
        state.assumptions.insert_bound(live.clone());
        state.end_storage_lifetime(identity);

        assert_eq!(state.assumptions.bounds(), &[(live, true)].into());
    }
}
