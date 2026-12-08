use crate::execution_guarantees::ExecutionAssumptions;
use std::collections::BTreeSet;
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_symbols::SymbolOrdinal;

use super::ExecutionState;
use crate::{ExecutionCondition, ExecutionPlace, ValueName};

#[test]
fn rewriting_shared_frames_retains_all_holders_and_distinct_equal_frames() {
    let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 3);

    let site: bray_bound_tree::BoundExecutionSite = expressions[0].into();

    let frame = Arc::new(crate::ExecutionDeferredValue {
        producers: [(
            site.into(),
            crate::ExecutionDeferredInvocation {
                callee: None,
                transition: None,
                entry: Arc::new(crate::ExecutionCallEvidence::default()),
                completed: None,
                reports: Default::default(),
                selection: [(input(3), true)].into(),
            },
        )]
        .into(),
        unknown: None,
    });

    let independent = Arc::new(frame.as_ref().clone());
    let mut state = ExecutionState::default();

    for (index, owner) in [(0, &frame), (1, &frame), (2, &independent)] {
        state
            .expressions
            .insert(expressions[index], input(index as u32).with_deferred_value(Arc::clone(owner)));
    }

    Arc::make_mut(state.entries.entry(site).or_default()).arguments.insert(
        ValueName::argument(SymbolOrdinal::new(0)),
        input(1).with_deferred_value(Arc::clone(&frame)),
    );

    state.update_entry_snapshots(
        |entry| (!entry.pending_execution).then_some(()),
        |entry, ()| entry.pending_execution = true,
    );

    let updated = state.expressions[&expressions[0]]
        .deferred_value()
        .expect("test value is a deferred frame")
        .clone();

    assert!(!Arc::ptr_eq(&updated, &frame));

    assert!(Arc::ptr_eq(
        &updated,
        state.expressions[&expressions[1]]
            .deferred_value()
            .expect("test value is a deferred frame")
    ));

    assert_eq!(
        updated.as_ref(),
        state.expressions[&expressions[2]]
            .deferred_value()
            .expect("test value is a deferred frame")
            .as_ref()
    );

    state.replace_deferred_value(&updated, None);

    assert!(state.expressions[&expressions[0]].deferred_value().is_none());

    assert!(state.expressions[&expressions[1]].deferred_value().is_none());

    assert!(state.expressions[&expressions[2]].deferred_value().is_some());

    assert!(
        state.entries[&site]
            .arguments
            .values()
            .all(|value| value.deferred_value().is_none())
    );
}

#[test]
fn private_admission_keeps_only_proved_owning_clauses() {
    let owner = input(0);
    let guard = input(3);
    let held = permission(2);

    let condition = ExecutionCondition::operation(
        bray_bound_tree::BoundOperator::LogicalOr,
        vec![
            ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![guard.clone()]),
            held.clone(),
        ],
    );

    for (owning, proved, selected) in [
        (true, true, None),
        (true, true, Some(true)),
        (false, true, None),
        (true, false, None),
        (true, true, Some(false)),
    ] {
        let mut witness = Arc::new(crate::execution_guarantees::ExecutionWitness::default());

        witness.carry(&condition, owning, &Default::default());

        let mut entry = crate::ExecutionCallEvidence::default();

        entry.witness_inputs.insert(owner.clone(), witness);

        let slot = ValueName::argument(SymbolOrdinal::new(0));
        let bounds = [ExecutionPlace::slot(4)].into();

        entry.addresses.insert(slot.clone(), [(owner.clone(), bounds)].into());

        if proved {
            condition.clone().assume(true, &mut entry.trusted_assumptions);
        }

        if let Some(selected) = selected {
            guard.clone().assume(selected, &mut entry.assumptions);
        }

        let state = ExecutionState::default();

        for (argument, forwarded) in [
            (owner.clone(), true),
            (owner.clone().borrowed(), false),
            (input(1), false),
        ] {
            let observes_address = argument.computed_value() == &owner;

            let mut child = crate::ExecutionCallEvidence {
                arguments: [(slot.clone(), argument)].into(),
                owned_inputs: [SymbolOrdinal::new(0)].into(),
                ..Default::default()
            };

            state.transfer_frame_admission(&entry, &mut child);

            assert_eq!(child.witness_inputs.contains_key(&owner), forwarded);

            assert_eq!(child.addresses.get(&slot), observes_address.then(|| &entry.addresses[&slot]));

            assert_eq!(
                child.trusted_assumptions.contains(&(condition.clone(), true)),
                forwarded && owning && proved && selected != Some(false)
            );

            if selected.is_none() {
                assert!(
                    !child.trusted_assumptions.contains(&(held.clone(), true)),
                    "an unknown guard cannot grant its owning consequent"
                );
            }
        }
    }
}

#[test]
fn retirement_respects_the_retained_loan_context() {
    let owner = input(0);
    let loan = owner.clone().borrowed();
    let mut state = ExecutionState::default();

    state.assumptions.insert((loan.clone(), true));
    state.retire_trusted_values([owner.clone()], BTreeSet::from([loan.clone()]));

    assert!(state.assumptions.contains(&(loan.clone(), true)));

    state.retire_trusted_values([owner], BTreeSet::new());

    assert!(!state.assumptions.contains(&(loan, true)));
}

#[test]
fn known_value_writes_revoke_only_borrowed_authority_on_the_changed_storage() {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");

    let condition = |value| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::predicate(
            symbol.into(),
            crate::test_support::empty_substitution(symbol.into()),
            vec![value],
        ))))
    };

    for scalar in [false, true] {
        let storage = |owner| {
            if scalar {
                return ExecutionCondition::scalar_observation(input(owner), input(4)).borrowed();
            }

            ExecutionCondition::owned_value(input(owner), input(4)).borrowed()
        };

        let observed = condition(storage(0));
        let other = condition(storage(1));
        let copied_value = condition(input(0));
        let mut state = ExecutionState::default();

        for (owner, condition) in [
            (input(0), &observed),
            (input(1), &other),
            (input(2), &copied_value),
        ] {
            state.carry_guarantee(owner, condition.clone());
            state.trusted_assumptions.insert((condition.clone(), true));
        }

        state.invalidate_contents(
            &[ExecutionPlace::slot(0)].into(),
            [ExecutionCondition::boolean(true)],
            &BTreeSet::new(),
            &crate::execution_guarantees::ObservationSet::default(),
            None,
        );

        assert!(!state.trusted_assumptions.contains(&(observed, true)));
        assert!(state.trusted_assumptions.contains(&(other, true)));
        assert!(state.trusted_assumptions.contains(&(copied_value, true)));
        assert!(!state.witnesses.contains_key(&input(0)));
        assert!(state.witnesses.contains_key(&input(1)));
        assert!(state.witnesses.contains_key(&input(2)));
    }
}

#[test]
fn a_transferred_tag_preserves_guards_without_preserving_mutable_payloads() {
    let owner = input(0);
    let observed = owner.clone().borrowed();

    let absent = ExecutionCondition::new(crate::ExecutionConditionKind::Literal(Arc::new(
        bray_symbols::ConstantValueData::new(
            crate::test_support::error_type(),
            bray_symbols::ConstantValueKind::NullableAbsent,
        ),
    )));

    let guard =
        ExecutionCondition::operation(bray_bound_tree::BoundOperator::NotEqual, vec![observed.clone(), absent.clone()]);

    let payload = observed.clone().project(StorageProjection::NullableValue).borrowed();

    for (snapshot, preserved) in [
        (observed, true),
        (
            ExecutionCondition::owned_value(
                owner.clone(),
                ExecutionCondition::constructed(
                    owner.discriminant(),
                    [(bray_bound_tree::StorageProjection::NullableValue, input(1))].into(),
                ),
            ),
            true,
        ),
        (
            ExecutionCondition::owned_value(
                owner.clone(),
                ExecutionCondition::constructed(
                    input(2).discriminant(),
                    [(bray_bound_tree::StorageProjection::NullableValue, input(1))].into(),
                ),
            ),
            false,
        ),
    ] {
        let mut state = ExecutionState::default();

        state.assumptions.extend([(guard.clone(), true), (payload.clone(), true)]);

        state
            .trusted_assumptions
            .extend([(guard.clone(), true), (payload.clone(), true)]);

        state.carry_guarantee(owner.clone(), guard.clone());
        state.carry_guarantee(owner.clone(), payload.clone());

        let mut retained = crate::execution_guarantees::ObservationSet::default();

        let current_guard = ExecutionCondition::operation(
            bray_bound_tree::BoundOperator::NotEqual,
            vec![snapshot.clone(), absent.clone()],
        );

        retained.insert(input(99));
        assert!(!retained.preserves(&guard));

        retained.insert_classified(snapshot, bray_bound_tree::StorageObservationKind::Discriminant);

        assert_eq!(
            retained.preserves(&guard),
            preserved,
            "owner identity alone cannot preserve a different tag"
        );

        state.invalidate_contents(&BTreeSet::new(), [owner.clone()], &BTreeSet::new(), &retained, None);

        if preserved {
            assert!(state.assumptions.contains(&(guard.clone(), true)));
        }

        assert_eq!(
            current_guard.prove_trusted(&state.trusted_assumptions, &state.assumptions) == Some(true),
            preserved,
            "historical tag facts cannot prove a replacement value's current tag"
        );

        assert!(!state.assumptions.contains(&(payload.clone(), true)));
        assert!(!state.trusted_assumptions.contains(&(payload.clone(), true)));
    }
}

#[test]
fn cleanup_keeps_observation_free_guarantees_with_unchanged_guards() {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

    let substitution = crate::test_support::empty_substitution(symbol.into());

    let predicate = |arguments: Vec<_>| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
            crate::ExecutionConditionKind::Predicate(symbol.into(), substitution, arguments.into()),
        ))))
    };

    let guard = input(0);
    let independent = predicate(Vec::new());

    let guarded = ExecutionCondition::operation(
        bray_bound_tree::BoundOperator::LogicalOr,
        vec![guard.clone(), independent.clone()],
    );

    let observed = ExecutionCondition::operation(
        bray_bound_tree::BoundOperator::LogicalOr,
        vec![guard.clone(), predicate(vec![input(1).borrowed()])],
    );

    for unchanged in [false, true] {
        let mut state = ExecutionState::default();

        state.trusted_assumptions.extend([
            (independent.clone(), true),
            (guarded.clone(), true),
            (observed.clone(), true),
        ]);

        let stable = if unchanged {
            BTreeSet::from([guard.clone(), input(1).borrowed()])
        } else {
            BTreeSet::new()
        };

        state.invalidate_cleanup(&stable.iter().cloned().collect(), &Default::default(), None, |_| None);

        assert!(state.trusted_assumptions.contains(&(independent.clone(), true)));

        assert_eq!(state.trusted_assumptions.contains(&(guarded.clone(), true)), unchanged);

        assert!(!state.trusted_assumptions.contains(&(observed.clone(), true)));
    }
}

fn input(ordinal: u32) -> ExecutionCondition {
    ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(ordinal)))
}

#[test]
fn cleanup_requires_the_complete_carrier_to_survive() {
    let owner = input(0);

    let marker = owner.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");

    let condition = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
        crate::ExecutionConditionKind::Predicate(
            symbol.into(),
            crate::test_support::empty_substitution(symbol.into()),
            [marker.clone().borrowed()].into(),
        ),
    ))));

    for complete in [false, true] {
        let mut state = ExecutionState::default();

        state.carry_guarantee(owner.clone(), condition.clone());
        state.trusted_assumptions.insert((condition.clone(), true));

        state.invalidate_cleanup(
            &[marker.clone(), marker.clone().borrowed()].into_iter().collect(),
            &[if complete {
                owner.clone()
            } else {
                marker.clone()
            }]
            .into_iter()
            .collect(),
            None,
            |_| None,
        );

        assert_eq!(state.witnesses.contains_key(&owner), complete);

        assert_eq!(state.trusted_assumptions.contains(&(condition.clone(), true)), complete);

        state.invalidate_trusted(&owner);

        assert!(state.witnesses.is_empty());

        assert!(!state.trusted_assumptions.contains(&(condition.clone(), true)));
    }
}

#[test]
fn cleanup_retains_copied_address_facts_only_without_owner_dependencies() {
    let pointer = input(0).project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let access = permission(0).with_equalities(&[(input(0), pointer.clone())].into());
    let stable = [pointer.clone()].into_iter().collect();

    for (owning, dependent) in [(false, false), (true, false), (false, true)] {
        let mut state = ExecutionState::default();
        let witness = Arc::make_mut(state.witnesses.entry(pointer.clone()).or_default());
        let support = witness.conditions.entry(access.clone()).or_default();

        support.witness = owning;
        support.addresses.insert(pointer.clone(), BTreeSet::new());

        if dependent {
            witness.dependencies.insert(ExecutionPlace::slot(1));
        }

        access.clone().assume(true, &mut state.trusted_assumptions);
        state.invalidate_cleanup(&stable, &Default::default(), None, |_| None);

        let survives = !owning && !dependent;

        assert_eq!(state.trusted_assumptions.contains(&(access.clone(), true)), survives);

        assert_eq!(
            state.witnesses.values().any(|witness| witness.conditions.contains_key(&access)),
            survives
        );

        state.invalidate_cleanup(&Default::default(), &Default::default(), None, |_| None);

        assert!(!state.trusted_assumptions.contains(&(access.clone(), true)));
    }
}

#[test]
fn cleanup_and_witness_selection_use_actual_overridden_children() {
    let parent = input(0);

    let left = parent.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let right = parent.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(1)));

    let parent_claim = permission(20);
    let left_claim = permission(21);
    let right_claim = permission(22);

    let stable = [
        parent_claim.clone(),
        left_claim.clone(),
        right_claim.clone(),
    ]
    .into_iter()
    .collect();

    for replacement in [
        input(1),
        ExecutionCondition::scalar_observation(left.clone(), left.clone()),
        ExecutionCondition::reference_value(left.clone(), left.clone()),
    ] {
        let actual = ExecutionCondition::constructed(
            parent.clone(),
            [(
                bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0)),
                replacement,
            )]
            .into(),
        );

        let mut state = ExecutionState::default();

        state.carry_guarantee(left.clone(), left_claim.clone());

        left_claim.clone().assume(true, &mut state.trusted_assumptions);

        assert!(state.owns_witness(&parent));
        assert!(!state.owns_witness(&actual));
        assert!(state.owned_witnesses([actual.clone()]).next().is_none());

        for (owner, condition) in [(&parent, &parent_claim), (&right, &right_claim)] {
            state.carry_guarantee(owner.clone(), condition.clone());

            condition.clone().assume(true, &mut state.trusted_assumptions);
        }

        for (owner, condition) in [
            (&parent, &parent_claim),
            (&left, &left_claim),
            (&right, &right_claim),
        ] {
            state.allocation_owners.insert(condition.clone(), owner.clone());
        }

        assert_eq!(
            state
                .owned_witnesses([actual.clone()])
                .map(|(owner, _)| owner.clone())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([parent.clone(), right.clone()])
        );

        state.invalidate_cleanup(&stable, &[actual].into_iter().collect(), None, |_| None);

        assert!(state.directly_carries_witness(&parent));
        assert!(state.directly_carries_witness(&right));
        assert!(!state.directly_carries_witness(&left));

        assert!(!state.trusted_assumptions.contains(&(left_claim.clone(), true)));

        assert_eq!(
            state.allocation_owners.values().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([parent.clone(), right.clone()])
        );
    }
}

fn permission(ordinal: u32) -> ExecutionCondition {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");

    ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
        crate::ExecutionConditionKind::Predicate(
            symbol.into(),
            crate::test_support::empty_substitution(symbol.into()),
            [input(ordinal), ExecutionCondition::boolean(true)].into(),
        ),
    ))))
}

#[test]
fn allocation_restrictions_survive_a_nullable_join_and_require_the_actual_owner() {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("OwnedAllocation");

    let allocation = ExecutionCondition::new(crate::ExecutionConditionKind::Predicate(
        symbol.into(),
        crate::test_support::empty_substitution(symbol.into()),
        [input(0), input(1), input(2)].into(),
    ));

    let guarded = ExecutionCondition::operation(
        bray_bound_tree::BoundOperator::LogicalOr,
        vec![
            input(3),
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(allocation.clone()))),
        ],
    );

    let owner = input(4);
    let actual = ExecutionCondition::owned_value(owner.clone(), ExecutionCondition::unknown());
    let mut present = ExecutionState::default();
    let absent = ExecutionState::default();

    present.allocation_owners.insert(allocation.clone(), owner.clone());

    for (mut joined, incoming) in [(absent.clone(), &present), (present.clone(), &absent)] {
        joined.merge_allocation_owners(incoming);
        joined.assume_contract_condition(guarded.clone());

        assert!(
            joined
                .call_trusted_assumptions([actual.clone().present()])
                .contains(&(guarded.clone(), true))
        );

        assert!(
            !joined
                .call_trusted_assumptions([actual.clone().borrowed()])
                .contains(&(guarded.clone(), true))
        );

        assert!(!joined.call_trusted_assumptions([input(0)]).contains(&(guarded.clone(), true)));

        let mut conflicting = ExecutionState::default();

        conflicting.allocation_owners.insert(allocation.clone(), input(5));

        joined.merge_allocation_owners(&conflicting);

        assert!(
            !joined
                .call_trusted_assumptions([actual.clone()])
                .contains(&(guarded.clone(), true))
        );
    }
}

#[test]
fn opaque_effect_requires_the_live_owner_of_a_retained_allocation_address() {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("OwnedAllocation");

    let valid_write = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

    let initialized = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("InitializedAs");

    let address = input(0);
    let owner = input(1);
    let bytes = input(3);
    let align = input(4);

    let allocation = ExecutionCondition::new(crate::ExecutionConditionKind::Predicate(
        symbol.into(),
        crate::test_support::empty_substitution(symbol.into()),
        [address.clone(), bytes.clone(), align.clone()].into(),
    ));

    let trusted = |condition| ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(condition)));

    let clause = trusted(allocation.clone());

    let permission = trusted(ExecutionCondition::new(crate::ExecutionConditionKind::Predicate(
        valid_write.into(),
        crate::test_support::empty_substitution(valid_write.into()),
        [address.clone(), bytes.clone()].into(),
    )));

    let contents = trusted(ExecutionCondition::new(crate::ExecutionConditionKind::Predicate(
        initialized.into(),
        crate::test_support::empty_substitution(initialized.into()),
        [address.clone()].into(),
    )));

    let mut state = ExecutionState::default();

    for condition in [&clause, &permission, &contents] {
        state.carry_guarantee(owner.clone(), condition.clone());

        condition.clone().assume(true, &mut state.trusted_assumptions);
    }

    state.allocation_owners.insert(allocation.clone(), owner.clone());

    let mut observations = crate::execution_guarantees::ObservationSet::default();

    observations.insert(bytes);
    observations.insert(align);
    observations.retain_allocation_address(&address);

    for (carrier, survives) in [(owner.clone(), true), (address, false), (input(2), false)] {
        let mut framed = state.clone();
        let owners = [carrier].into_iter().collect();

        framed.invalidate_cleanup(&observations, &owners, None, |predicate| {
            (predicate == bray_symbols::PredicateDefinitionSymbolId::from(valid_write)).then_some(&[0])
        });

        assert_eq!(framed.allocation_owners.contains_key(&allocation), survives);

        assert_eq!(framed.trusted_assumptions.contains(&(clause.clone(), true)), survives);

        assert_eq!(framed.trusted_assumptions.contains(&(permission.clone(), true)), survives);

        assert!(!framed.trusted_assumptions.contains(&(contents.clone(), true)));
    }
}

#[test]
fn only_recorded_admitted_owners_keep_unavailable_entry_authority() {
    use crate::test_support::{error_type, expression_unit, push_expression};
    use bray_bound_tree::{BoundErrorExpression, BoundExpression, BoundUnitId};

    let (_, expressions) = expression_unit(BoundUnitId::new(41), |tree, origin| {
        vec![
            push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, error_type()))),
            push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, error_type()))),
        ]
    });

    let invocation = expressions[0].into();
    let pending = expressions[1].into();
    let owner = input(0);
    let condition = permission(2);

    let term = crate::test_support::semantic_values()
        .intern_constant_term(bray_symbols::ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))
        .expect("the extraction's formal input");

    for (owned, recorded, own_context, extracted) in [
        (true, true, true, false),
        (false, true, true, false),
        (true, false, true, false),
        (true, true, false, false),
        (false, true, true, true),
        (false, false, true, true),
        (false, true, false, true),
    ] {
        let captured = (owned || extracted) && recorded;
        let accepted = captured && own_context;
        let mut state = ExecutionState::default();

        state.carry_guarantee(owner.clone(), condition.clone());

        condition.clone().assume(true, &mut state.trusted_assumptions);

        state.allocation_owners.insert(condition.clone(), owner.clone());

        state.entries.insert(
            invocation,
            crate::ExecutionCallEvidence {
                outputs: Default::default(),
                arguments: [(ValueName::argument(SymbolOrdinal::new(0)), owner.clone())].into(),
                owned_inputs: if owned {
                    [SymbolOrdinal::new(0)].into()
                } else {
                    [].into()
                },
                witness_inputs: if captured {
                    [(owner.clone(), Arc::clone(&state.witnesses[&owner]))].into()
                } else {
                    Default::default()
                },
                witness_allocations: if captured {
                    [(condition.clone(), owner.clone())].into()
                } else {
                    Default::default()
                },
                extracted_values: if extracted {
                    [(term, owner.clone())].into()
                } else {
                    Default::default()
                },
                trusted_assumptions: state.trusted_assumptions.clone(),
                ..crate::ExecutionCallEvidence::default()
            }
            .into(),
        );

        let mut captured = state.entries[&invocation].clone();

        Arc::make_mut(&mut captured).pending_execution = true;
        state.entries.insert(pending, captured);
        state.suspend_owned_witnesses(&BTreeSet::from([owner.clone()]));

        assert!(!state.trusted_assumptions.contains(&(condition.clone(), true)));

        state.invalidate_cleanup(
            &Default::default(),
            &Default::default(),
            own_context.then_some(invocation),
            |_| None,
        );

        assert!(!state.witnesses.contains_key(&owner));
        assert!(!state.allocation_owners.contains_key(&condition));

        assert_eq!(state.entries[&pending].witness_inputs.contains_key(&owner), accepted);

        assert_eq!(state.entries[&pending].witness_allocations.contains_key(&condition), accepted);

        assert!(!state.trusted_assumptions.contains(&(condition.clone(), true)));

        assert_eq!(
            state.entries[&pending].trusted_assumptions.contains(&(condition.clone(), true)),
            accepted,
            "pending admission must agree with its exact private owning carrier"
        );

        let returned = [owner.clone()].into_iter().collect();

        if accepted {
            let mut changed = state.clone();

            changed.invalidate_referents(
                &[input(2)],
                &BTreeSet::new(),
                &BTreeSet::new(),
                &BTreeSet::new(),
                &Default::default(),
                None,
            );

            let after_write = changed.entries[&pending].clone();

            assert!(
                !after_write.trusted_assumptions.contains(&(condition.clone(), true)),
                "actual external observation mutation revokes historical admission"
            );

            changed.resume_owned_witnesses(&after_write, &returned);

            assert!(!changed.trusted_assumptions.contains(&(condition.clone(), true)));

            let mut dropped = state.clone();

            dropped.retire_trusted_values([owner.clone()], BTreeSet::new());

            let dropped_entry = Arc::clone(&dropped.entries[&pending]);

            dropped.resume_owned_witnesses(&dropped_entry, &returned);

            assert!(
                !dropped.trusted_assumptions.contains(&(condition.clone(), true)),
                "discarded authority cannot resume from a saved entry"
            );
        }

        let entry = state.entries[&pending].clone();

        state.resume_owned_witnesses(&entry, &returned);

        assert_eq!(
            condition.prove_trusted(&state.trusted_assumptions, &state.assumptions) == Some(true),
            accepted
        );

        assert_eq!(state.allocation_owners.contains_key(&condition), accepted);
    }
}

#[test]
fn call_join_retains_possible_address_bounds_without_preserving_unproven_facts() {
    let argument = ValueName::argument(SymbolOrdinal::new(0));
    let address = input(2);
    let condition = permission(2);
    let mut left = crate::ExecutionCallEvidence::default();
    let mut right = crate::ExecutionCallEvidence::default();

    for (entry, owner) in [(&mut left, 30), (&mut right, 31)] {
        entry
            .addresses
            .entry(argument.clone())
            .or_default()
            .insert(address.clone(), BTreeSet::from([ExecutionPlace::slot(owner)]));
    }

    condition.clone().assume(true, &mut left.trusted_assumptions);

    assert!(left.intersect(&right, &Default::default()));
    assert_eq!(left.addresses[&argument][&address].len(), 2);
    assert!(!left.prove_trusted_requirements(&[condition]).is_ok());
    assert!(!left.intersect(&right, &Default::default()));
}

#[test]
fn address_bounds_lookup_uses_only_live_facts_on_the_complete_carrier() {
    let owner = ExecutionPlace::slot(30);
    let carrier = input(2);

    let address = ExecutionCondition::new(crate::ExecutionConditionKind::Projection(
        StorageProjection::TupleElement(SymbolOrdinal::new(0)),
        Arc::new(carrier.clone()),
    ));

    let access = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(address.clone())));

    let mut state = ExecutionState::default();

    Arc::make_mut(state.witnesses.entry(carrier).or_default())
        .conditions
        .entry(access.clone())
        .or_default()
        .addresses
        .insert(address.clone(), BTreeSet::from([owner.clone()]));

    assert!(state.address_dependencies(&address).is_empty());
    access.clone().assume(true, &mut state.trusted_assumptions);

    assert_eq!(
        state.address_dependencies(&address),
        std::collections::BTreeMap::from([(address.clone(), BTreeSet::from([owner]))])
    );

    assert!(state.address_dependencies(&input(3)).is_empty());

    let field = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0));
    let object = ExecutionCondition::constructed(input(2), [(field, address.clone())].into());
    let borrowed = object.clone().borrowed();

    assert_eq!(state.address_dependencies(&borrowed), state.address_dependencies(&address));

    assert!(
        state.owned_result(&borrowed).is_empty(),
        "an observed address bound grants no ownership"
    );

    let cleared = object.with_component(&[field], ExecutionCondition::boolean(false)).borrowed();

    assert!(
        state.address_dependencies(&cleared).is_empty(),
        "the old field snapshot is no longer current"
    );

    state.trusted_assumptions.clear();
    assert!(state.address_dependencies(&address).is_empty());
}

#[test]
fn copyable_access_facts_expire_without_creating_ownership_witnesses() {
    let pointer = input(2);
    let access = permission(2);
    let owner = ExecutionPlace::slot(30);
    let mut state = ExecutionState::default();

    state.current.insert(owner.clone(), input(30));

    Arc::make_mut(state.witnesses.entry(pointer.clone()).or_default())
        .conditions
        .entry(access.clone())
        .or_default()
        .addresses
        .insert(pointer.clone(), BTreeSet::from([owner.clone()]));

    access.clone().assume(true, &mut state.trusted_assumptions);
    assert!(!state.directly_carries_witness(&pointer));
    assert!(state.trusted_assumptions.contains(&(access.clone(), true)));
    state.invalidate_trusted_roots(&BTreeSet::from([owner.root]));
    assert!(!state.trusted_assumptions.contains(&(access, true)));
    assert!(!state.directly_carries_witness(&pointer));
}

#[test]
fn address_expiry_retires_only_bound_clauses_of_a_complete_carrier() {
    for (whole_lifetime, by_root) in [(false, false), (false, true), (true, true)] {
        let carrier = input(20);
        let marker = permission(1);
        let access = permission(2);
        let owner = ExecutionPlace::slot(30);
        let mut state = ExecutionState::default();

        state.current.insert(owner.clone(), input(30));

        let compound = ExecutionCondition::operation(
            bray_bound_tree::BoundOperator::LogicalAnd,
            vec![marker.clone(), access.clone()],
        );

        state.carry_guarantee(carrier.clone(), compound.clone());
        compound.assume(true, &mut state.trusted_assumptions);

        let witness = state
            .witnesses
            .get_mut(&carrier)
            .expect("the complete carrier owns its clauses");

        Arc::make_mut(witness)
            .conditions
            .get_mut(&access)
            .expect("the access conjunct is retained")
            .addresses
            .insert(input(2), BTreeSet::from([owner.clone()]));

        if whole_lifetime {
            Arc::make_mut(witness).dependencies.insert(owner.clone());
        }

        if by_root {
            state.invalidate_trusted_roots(&BTreeSet::from([owner.root]));
        } else {
            state.invalidate_trusted(&input(30));
        }

        assert!(!state.trusted_assumptions.contains(&(access, true)));

        assert_eq!(state.trusted_assumptions.contains(&(marker.clone(), true)), !whole_lifetime);

        if !whole_lifetime {
            assert!(state.directly_carries_witness(&carrier));
            state.invalidate_trusted(&carrier);
            assert!(!state.trusted_assumptions.contains(&(marker, true)));
        }
    }
}

#[test]
fn equal_payload_values_do_not_merge_distinct_address_storage_lifetimes() {
    let carrier = input(20);
    let mut state = ExecutionState::default();

    for ordinal in [30, 31] {
        let owner = ExecutionPlace::slot(ordinal);
        let access = permission(ordinal);

        state.current.insert(owner.clone(), ExecutionCondition::boolean(false));

        state.carry_guarantee(carrier.clone(), access.clone());
        access.clone().assume(true, &mut state.trusted_assumptions);

        Arc::make_mut(state.witnesses.get_mut(&carrier).expect("one carrier retains both addresses"))
            .conditions
            .get_mut(&access)
            .expect("each access has its own clause")
            .addresses
            .insert(input(ordinal), BTreeSet::from([owner]));
    }

    state.invalidate_trusted_roots(&BTreeSet::from([ExecutionPlace::slot(30).root]));

    state.invalidate_trusted(&ExecutionCondition::boolean(false));
    assert!(!state.trusted_assumptions.contains(&(permission(30), true)));
    assert!(state.trusted_assumptions.contains(&(permission(31), true)));
}

#[test]
fn ordinary_nullable_guards_do_not_share_sibling_address_bounds() {
    let root = input(0);

    let payload = root.clone().project(StorageProjection::NullableValue);

    let marker = payload.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let address = payload.project(StorageProjection::TupleElement(SymbolOrdinal::new(1)));

    let absent = ExecutionCondition::new(crate::ExecutionConditionKind::Literal(Arc::new(
        bray_symbols::ConstantValueData::new(
            crate::test_support::error_type(),
            bray_symbols::ConstantValueKind::NullableAbsent,
        ),
    )));

    let guard = ExecutionCondition::operation(bray_bound_tree::BoundOperator::Equal, vec![root, absent]);

    let guarded =
        |claim| ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalOr, vec![guard.clone(), claim]);

    let marker = guarded(permission(1).with_equalities(&[(input(1), marker)].into()));
    let access = guarded(permission(2).with_equalities(&[(input(2), address.clone())].into()));

    let condition =
        ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalAnd, vec![marker.clone(), access.clone()]);

    let owners = BTreeSet::from([ExecutionPlace::slot(30)]);

    let mut witness = Arc::new(crate::execution_guarantees::ExecutionWitness::default());

    witness.carry(&condition, true, &[(address.clone(), owners.clone())].into());

    assert!(witness.conditions[&marker].addresses.is_empty());

    assert_eq!(witness.conditions[&access].addresses.get(&address), Some(&owners));
}

#[test]
fn referent_writes_preserve_nullable_owner_guards_and_retire_access_claims() {
    for stable_descriptor in [false, true] {
        let carrier = input(0);

        let payload = carrier.clone().project(StorageProjection::NullableValue);

        let marker = payload.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

        let pointer = payload.project(StorageProjection::TupleElement(SymbolOrdinal::new(1)));

        let absent = ExecutionCondition::new(crate::ExecutionConditionKind::Literal(Arc::new(
            bray_symbols::ConstantValueData::new(
                crate::test_support::error_type(),
                bray_symbols::ConstantValueKind::NullableAbsent,
            ),
        )));

        let guard = ExecutionCondition::operation(bray_bound_tree::BoundOperator::Equal, vec![carrier.clone(), absent]);

        let guarded = |subject| {
            ExecutionCondition::operation(
                bray_bound_tree::BoundOperator::LogicalOr,
                vec![
                    guard.clone(),
                    permission(1).with_equalities(&[(input(1), subject)].into()),
                ],
            )
        };

        let ownership = guarded(ExecutionCondition::new(crate::ExecutionConditionKind::Borrowed(Arc::new(
            marker,
        ))));

        let access = guarded(pointer.clone());
        let mut state = ExecutionState::default();

        for condition in [&ownership, &access] {
            condition.clone().assume(true, &mut state.trusted_assumptions);

            state.carry_guarantee(carrier.clone(), condition.clone());
        }

        let addresses = if stable_descriptor {
            BTreeSet::from([pointer.owner_identity().clone()])
        } else {
            BTreeSet::new()
        };

        let stable_values = if stable_descriptor {
            [pointer.clone()].into_iter().collect()
        } else {
            Default::default()
        };

        state.invalidate_referents(&[pointer], &addresses, &BTreeSet::new(), &BTreeSet::new(), &stable_values, None);

        assert!(state.trusted_assumptions.contains(&(ownership.clone(), true)));

        assert!(state.witnesses[&carrier].conditions.contains_key(&ownership));

        assert!(!state.trusted_assumptions.contains(&(access.clone(), true)));
        assert!(!state.witnesses[&carrier].conditions.contains_key(&access));

        state.invalidate_contents(&BTreeSet::new(), [carrier], &BTreeSet::new(), &Default::default(), None);

        assert!(!state.trusted_assumptions.contains(&(ownership, true)));
    }
}

#[test]
fn guarded_refinement_preserves_only_the_derived_clauses_address_dependencies() {
    for select_marker in [false, true] {
        let carrier = input(20);
        let marker = permission(1);
        let access = permission(2);
        let flag = input(10);
        let owner = ExecutionPlace::slot(30);

        let guarded = ExecutionCondition::operation(
            bray_bound_tree::BoundOperator::LogicalOr,
            vec![
                ExecutionCondition::operation(
                    bray_bound_tree::BoundOperator::LogicalAnd,
                    vec![flag.clone(), marker.clone()],
                ),
                ExecutionCondition::operation(
                    bray_bound_tree::BoundOperator::LogicalAnd,
                    vec![
                        ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![flag.clone()]),
                        access.clone(),
                    ],
                ),
            ],
        );

        let mut state = ExecutionState::default();

        state.carry_guarantee(carrier.clone(), guarded.clone());
        guarded.clone().assume(true, &mut state.trusted_assumptions);

        Arc::make_mut(
            state
                .witnesses
                .get_mut(&carrier)
                .expect("the conditional has one complete carrier"),
        )
        .conditions
        .get_mut(&guarded)
        .expect("the guarded clause is retained")
        .addresses
        .insert(input(2), BTreeSet::from([owner.clone()]));

        state.assumptions.insert((flag, select_marker));
        state.refine_witnesses();

        assert_eq!(state.trusted_assumptions.contains(&(marker.clone(), true)), select_marker);

        assert_eq!(state.trusted_assumptions.contains(&(access.clone(), true)), !select_marker);

        state.invalidate_trusted_roots(&BTreeSet::from([owner.root]));

        assert_eq!(state.trusted_assumptions.contains(&(marker, true)), select_marker);

        assert!(!state.trusted_assumptions.contains(&(access, true)));
    }
}

#[test]
fn guarded_refinement_never_promotes_unproved_carrier_obligations() {
    for guard_holds in [false, true] {
        let predicate = permission(2);
        let guard = input(3);

        let conditional = ExecutionCondition::operation(
            bray_bound_tree::BoundOperator::LogicalOr,
            vec![guard.clone(), predicate.clone()],
        );

        let mut state = ExecutionState::default();

        state.carry_guarantee(input(0), predicate.clone());
        state.carry_guarantee(input(0), conditional.clone());
        conditional.assume(true, &mut state.trusted_assumptions);
        state.assumptions.insert((guard, guard_holds));
        state.refine_witnesses();

        assert_eq!(state.trusted_assumptions.contains(&(predicate, true)), !guard_holds);
    }
}

#[test]
fn discharging_a_guard_never_borrows_authority_from_another_carrier() {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

    let substitution = crate::test_support::empty_substitution(symbol.into());

    let predicate = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
        crate::ExecutionConditionKind::Predicate(
            symbol.into(),
            substitution,
            [input(2).borrowed(), ExecutionCondition::boolean(true)].into(),
        ),
    ))));

    let guard = input(3);

    let conditional = ExecutionCondition::operation(
        bray_bound_tree::BoundOperator::LogicalOr,
        vec![guard.clone(), predicate.clone()],
    );

    let mut state = ExecutionState::default();

    state.carry_guarantee(input(0), conditional.clone());
    state.carry_guarantee(input(1), predicate.clone());
    conditional.assume(true, &mut state.trusted_assumptions);

    predicate.clone().assume(true, &mut state.trusted_assumptions);

    state.assumptions.insert((guard.clone(), true));

    state.refine_witnesses();

    assert!(!state.witnesses[&input(0)].conditions.contains_key(&predicate));

    assert!(state.witnesses[&input(1)].conditions.contains_key(&predicate));

    state.assumptions = [(guard, false)].into();
    state.refine_witnesses();

    assert!(state.witnesses[&input(0)].conditions.contains_key(&predicate));
}

#[test]
fn repeated_cleanup_does_not_revive_old_evidence_or_retire_its_sibling() {
    use crate::test_support::{error_type, expression_unit, push_block, push_expression};

    use bray_bound_tree::{
        BoundErrorExpression, BoundExpression, BoundUnitId, BoundUnitKind, StorageAccess, StorageAccessRoot,
        StorageIdentity, StorageMutation, StoragePlanBuilder,
    };

    use bray_symbols::TypeAssociatedLifecycleSlot;

    let unit = BoundUnitId::new(1);
    let mut boundary = None;

    let (bound, expressions) = expression_unit(unit, |tree, origin| {
        boundary = Some(push_block(tree, origin, []));

        vec![push_expression(
            tree,
            BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
        )]
    });

    let occurrence = bray_bound_tree::BoundExecutionSite::Node(boundary.expect("test boundary").into());

    let mut storage = StoragePlanBuilder::new(unit, BoundUnitKind::CallableBody);

    let root = storage
        .push_identity(StorageIdentity::Temporary(expressions[0]))
        .expect("fixture identity must fit its identity space");

    let source = bound
        .tree()
        .expression(expressions[0])
        .expect("fixture expression must exist in its bound unit")
        .origin()
        .source_anchor();

    let access = storage
        .push_access(StorageAccess::new(
            StorageAccessRoot::Storage(root),
            [],
            error_type(),
            source,
            false,
        ))
        .expect("fixture access must fit its identity space");

    let mutation = |part| {
        StorageMutation::Cleanup(bray_bound_tree::StorageCleanupAction {
            occurrence,
            operation: bray_bound_tree::AnalysisOperationId::new(access.unit(), 0),
            access,
            part,
            kind: bray_bound_tree::StorageCleanupActionKind::Lifecycle(TypeAssociatedLifecycleSlot::Destructor),
        })
    };

    let place = ExecutionPlace::slot(0);

    let old = ExecutionCondition::post_state(
        mutation(0),
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place))),
    );

    let sibling = ExecutionCondition::post_state(
        mutation(1),
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place))),
    );

    let mut state = ExecutionState::default();

    state.carry_guarantee(old.clone(), old.clone());
    state.carry_guarantee(sibling.clone(), sibling.clone());

    state.trusted_assumptions.extend([(old.clone(), true), (sibling.clone(), true)]);

    let marker = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0));
    let payload = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(1));
    let unchanged = input(1);

    state.current.insert(
        place.clone(),
        ExecutionCondition::constructed(old.clone(), [(marker, unchanged.clone()), (payload, old.clone())].into()),
    );

    state
        .current
        .insert(place.clone().project(&[marker]).expect("tuple projection"), unchanged.clone());

    state
        .current
        .insert(place.clone().project(&[payload]).expect("tuple projection"), old.clone());

    state.entries.insert(
        occurrence,
        crate::ExecutionCallEvidence {
            trusted_boundary: true,
            pending_execution: true,
            arguments: [(ValueName::initial(&place), old.clone())].into(),
            assumptions: [(old.clone(), true)].into(),
            trusted_assumptions: [(old.clone(), true)].into(),
            ..Default::default()
        }
        .into(),
    );

    state.retire_evaluation(mutation(0));

    let current = place.value_in(&state.current).expect("retired value retains known components");

    assert_eq!(current.clone().project(marker), unchanged);
    assert_eq!(current.project(payload), ExecutionCondition::unknown());

    state.assign(place.clone(), old.clone());

    assert!(!state.owns_witness(&old));
    assert!(!state.trusted_assumptions.contains(&(old, true)));
    assert!(state.owns_witness(&sibling));
    assert!(state.trusted_assumptions.contains(&(sibling, true)));

    assert_eq!(
        state.entries[&occurrence].arguments[&ValueName::initial(&place)],
        ExecutionCondition::unknown()
    );

    assert!(state.entries[&occurrence].trusted_assumptions.is_empty());
}

#[test]
fn content_changes_keep_unchanged_component_guarantees_until_the_owner_ends() {
    let owner = ExecutionPlace::slot(0);
    let carrier = input(0);

    let marker = carrier.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let payload = carrier.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(1)));

    let preserved = marker.clone().borrowed();

    let conditions = [
        preserved.clone(),
        payload.borrowed(),
        carrier.clone().borrowed(),
    ];

    let mut state = ExecutionState::default();

    state.current.insert(owner.clone(), carrier.clone());

    for condition in conditions {
        state.carry_guarantee(carrier.clone(), condition.clone());
        state.trusted_assumptions.insert((condition, true));
    }

    state.invalidate_contents(
        &BTreeSet::from([owner]),
        [carrier.clone()],
        &BTreeSet::new(),
        &[marker].into_iter().collect(),
        None,
    );

    assert_eq!(
        state.trusted_assumptions,
        ExecutionAssumptions::from([(preserved.clone(), true)])
    );

    assert!(state.witnesses[&carrier].conditions.contains_key(&preserved));

    state.retire_trusted_values([carrier], BTreeSet::new());
    assert!(state.trusted_assumptions.is_empty());
}

#[test]
fn content_changes_keep_spatial_evidence_but_never_extend_its_carrier_or_storage() {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

    let substitution = crate::test_support::empty_substitution(symbol.into());
    let owner = ExecutionPlace::slot(0);
    let carrier = input(1);

    let spatial = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
        crate::ExecutionConditionKind::Predicate(
            symbol.into(),
            substitution,
            [carrier.clone(), ExecutionCondition::boolean(true)].into(),
        ),
    ))));

    let observed = input(0).borrowed();
    let mut state = ExecutionState::default();

    state.current.insert(owner.clone(), input(0));

    Arc::make_mut(state.witnesses.entry(carrier.clone()).or_default()).dependencies = BTreeSet::from([owner.clone()]);

    state.carry_guarantee(carrier.clone(), spatial.clone());
    state.carry_guarantee(carrier.clone(), observed.clone());

    state.trusted_assumptions.extend([(spatial.clone(), true), (observed, true)]);

    let stable = BTreeSet::from([symbol.into()]);

    state.invalidate_contents(&BTreeSet::from([owner.clone()]), [input(0)], &stable, &Default::default(), None);

    assert_eq!(state.trusted_assumptions, ExecutionAssumptions::from([(spatial.clone(), true)]));

    assert!(!state.witnesses[&carrier].dependencies.is_empty());

    let mut ended = state.clone();

    ended.invalidate_trusted_roots(&BTreeSet::from([owner.root]));
    assert!(ended.trusted_assumptions.is_empty());

    assert!(ended.witnesses.values().all(|witness| witness.dependencies.is_empty()));

    // A carrier can establish a condition about a separate pointer. Overwriting
    // that carrier must revoke the condition even though the pointer is unchanged.
    let external = input(2);

    state.witnesses = Default::default();
    state.carry_guarantee(external.clone(), spatial.clone());

    state.invalidate_contents(&BTreeSet::new(), [external], &stable, &Default::default(), None);

    assert!(state.trusted_assumptions.is_empty());

    assert!(state.witnesses.values().all(|witness| witness.conditions.is_empty()));

    let mut overwritten = ExecutionState::default();

    overwritten.carry_guarantee(carrier.clone(), spatial.clone());
    overwritten.trusted_assumptions.insert((spatial, true));

    overwritten.invalidate_contents(&BTreeSet::new(), [carrier], &stable, &Default::default(), None);

    assert!(overwritten.trusted_assumptions.is_empty());
}

#[test]
fn content_changes_retain_intermediate_lifetime_dependencies_without_old_guarantees() {
    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

    let substitution = crate::test_support::empty_substitution(symbol.into());
    let owner = ExecutionPlace::slot(0);
    let intermediate = ExecutionPlace::slot(1);
    let carrier = input(2);

    let spatial = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
        crate::ExecutionConditionKind::Predicate(
            symbol.into(),
            substitution,
            [carrier.clone(), ExecutionCondition::boolean(true)].into(),
        ),
    ))));

    let mut state = ExecutionState::default();

    state.current.insert(owner.clone(), input(0));
    state.current.insert(intermediate.clone(), input(1));

    Arc::make_mut(state.witnesses.entry(input(1)).or_default()).dependencies = BTreeSet::from([owner.clone()]);

    Arc::make_mut(state.witnesses.entry(carrier.clone()).or_default()).dependencies = BTreeSet::from([intermediate]);

    state.carry_guarantee(carrier, spatial.clone());
    state.trusted_assumptions.insert((spatial.clone(), true));

    state.invalidate_contents(
        &BTreeSet::from([owner.clone()]),
        [input(0)],
        &BTreeSet::from([symbol.into()]),
        &Default::default(),
        None,
    );

    assert_eq!(state.trusted_assumptions, ExecutionAssumptions::from([(spatial, true)]));

    assert!(!state.witnesses[&input(1)].dependencies.is_empty());

    state.invalidate_trusted_roots(&BTreeSet::from([owner.root]));
    assert!(state.trusted_assumptions.is_empty());

    assert!(state.witnesses.values().all(|witness| witness.dependencies.is_empty()));
}
#[test]
fn retiring_a_container_preserves_only_its_transferred_child_value() {
    let place = ExecutionPlace::slot(0);
    let root = ValueName::initial(&place);

    let left = root.clone().component(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let right = root.clone().component(StorageProjection::TupleElement(SymbolOrdinal::new(1)));

    let child = ExecutionCondition::new(crate::ExecutionConditionKind::Input(left));
    let mut state = ExecutionState::default();

    for value in [
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(root.clone())),
        child.clone(),
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(right)),
    ] {
        state.carry_guarantee(value.clone(), value.clone());
        state.trusted_assumptions.insert((value, true));
    }

    let retained = BTreeSet::from([child.clone()]);
    let mut moved = state.clone();

    moved.retire_trusted_values(
        [ExecutionCondition::new(
            crate::ExecutionConditionKind::Input(root.clone()),
        )],
        &retained,
    );

    assert_eq!(
        moved
            .witnesses
            .iter()
            .filter(|(_, witness)| !witness.conditions.is_empty())
            .map(|(carrier, _)| carrier)
            .cloned()
            .collect::<BTreeSet<_>>(),
        retained
    );

    assert_eq!(moved.trusted_assumptions, ExecutionAssumptions::from([(child.clone(), true)]));

    // Retaining a value cannot extend the storage required by its witness.
    Arc::make_mut(state.witnesses.entry(child).or_default()).dependencies = BTreeSet::from([place.clone()]);

    state.invalidate_trusted_roots(&BTreeSet::from([place.root]));

    state.retire_trusted_values(
        [ExecutionCondition::new(
            crate::ExecutionConditionKind::Input(root),
        )],
        &retained,
    );

    assert!(state.witnesses.values().all(|witness| witness.conditions.is_empty()));

    assert!(state.trusted_assumptions.is_empty());
}

#[test]
fn invalidation_follows_long_chains_and_cycles_without_retiring_independent_witnesses() {
    let mut state = ExecutionState::default();

    for ordinal in 1..=512 {
        let dependency = ExecutionPlace::slot(ordinal);
        let carrier = input(ordinal + 1);

        state.current.insert(dependency.clone(), input(ordinal));

        Arc::make_mut(state.witnesses.entry(carrier.clone()).or_default()).dependencies = BTreeSet::from([dependency]);

        state.carry_guarantee(carrier.clone(), carrier.clone());
        state.trusted_assumptions.insert((carrier, true));
    }

    let cycle = ExecutionPlace::slot(514);
    let independent = input(1000);

    state.current.insert(cycle.clone(), input(513));

    Arc::make_mut(state.witnesses.entry(input(1)).or_default()).dependencies = BTreeSet::from([cycle]);

    state.carry_guarantee(independent.clone(), independent.clone());

    state.trusted_assumptions.insert((independent.clone(), true));

    for batch in 0..3 {
        let mut state = state.clone();

        if batch == 1 {
            state.invalidate_trusted_roots(&BTreeSet::from([
                ExecutionPlace::slot(1).root,
                ExecutionPlace::slot(256).root,
            ]));
        } else if batch == 2 {
            state.invalidate_contents(
                &BTreeSet::from([ExecutionPlace::slot(1), ExecutionPlace::slot(256)]),
                [input(1), input(256)],
                &BTreeSet::new(),
                &Default::default(),
                None,
            );

            assert!(state.trusted_assumptions.contains(&(input(2), true)));
            assert!(!state.trusted_assumptions.contains(&(input(256), true)));

            assert_eq!(
                state
                    .witnesses
                    .values()
                    .filter(|witness| !witness.dependencies.is_empty())
                    .count(),
                513
            );

            state.invalidate_trusted_roots(&BTreeSet::from([ExecutionPlace::slot(1).root]));
        } else {
            state.invalidate_trusted(&input(1));
        }

        assert_eq!(
            state
                .witnesses
                .iter()
                .filter(|(_, witness)| !witness.conditions.is_empty())
                .map(|(carrier, _)| carrier)
                .cloned()
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([independent.clone()])
        );

        assert_eq!(
            state.trusted_assumptions,
            ExecutionAssumptions::from([(independent.clone(), true)])
        );

        assert!(state.witnesses.values().all(|witness| witness.dependencies.is_empty()));
    }
}

#[test]
fn invalidation_overlaps_parent_and_child_paths_but_preserves_siblings_and_snapshots() {
    let root = ValueName::argument(SymbolOrdinal::new(0));

    let left = root.clone().component(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let child = left.clone().component(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let right = root.clone().component(StorageProjection::TupleElement(SymbolOrdinal::new(1)));

    let changed = ExecutionCondition::new(crate::ExecutionConditionKind::Input(left));

    let captured = ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
        condition: Arc::new(changed.clone()),
        captured: true,
    });

    let live = ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
        condition: Arc::new(changed.clone()),
        captured: false,
    });

    let mut state = ExecutionState::default();

    for (place, ordinal) in [root, child, right].into_iter().zip(0u32..) {
        let dependency = ExecutionPlace::slot(ordinal + 10);
        let carrier = input(ordinal + 20);

        state.current.insert(
            dependency.clone(),
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(place)),
        );

        Arc::make_mut(state.witnesses.entry(carrier.clone()).or_default()).dependencies = BTreeSet::from([dependency]);

        state.carry_guarantee(carrier.clone(), carrier.clone());
        state.trusted_assumptions.insert((carrier, true));
    }

    state.assumptions.insert((changed.clone(), true));
    state.assumptions.insert((changed.clone().borrowed(), true));
    state.trusted_assumptions.insert((captured.clone(), true));
    state.trusted_assumptions.insert((live, true));
    state.invalidate_trusted(&changed);

    assert_eq!(
        state
            .witnesses
            .iter()
            .filter(|(_, witness)| !witness.conditions.is_empty())
            .map(|(carrier, _)| carrier)
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([input(22)])
    );

    assert_eq!(
        state.trusted_assumptions,
        ExecutionAssumptions::from([(captured, true), (input(22), true)])
    );

    assert_eq!(state.assumptions, ExecutionAssumptions::from([(changed, true)]));

    assert_eq!(
        state
            .witnesses
            .values()
            .filter(|witness| !witness.dependencies.is_empty())
            .count(),
        1
    );
}

#[test]
fn witness_lookup_preserves_component_overlap_and_entry_snapshots() {
    let root = ValueName::argument(SymbolOrdinal::new(0));

    let child = ExecutionCondition::new(crate::ExecutionConditionKind::Input(
        root.clone().component(StorageProjection::TupleElement(SymbolOrdinal::new(0))),
    ));

    let sibling = ExecutionCondition::new(crate::ExecutionConditionKind::Input(
        root.clone().component(StorageProjection::TupleElement(SymbolOrdinal::new(1))),
    ));

    let parent = ExecutionCondition::new(crate::ExecutionConditionKind::Input(root));
    let mut state = ExecutionState::default();

    for value in (1..=512).map(input) {
        state.carry_guarantee(value.clone(), value);
    }

    state.carry_guarantee(child.clone(), parent.clone());
    state.trusted_assumptions.insert((parent.clone(), true));

    assert!(state.owns_witness(&child));
    assert!(!state.owns_witness(&sibling));

    state.assumptions.insert((parent.clone(), true));

    assert!(!state.owns_witness(&child));

    state.assumptions.clear();

    state.trusted_assumptions = ExecutionAssumptions::from([(
        ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
            condition: Arc::new(parent.clone().borrowed()),
            captured: true,
        }),
        true,
    )]);

    assert!(!state.owns_witness(&child));

    let live =
        ExecutionCondition::new(crate::ExecutionConditionKind::Entry { condition: Arc::new(parent), captured: false });

    state
        .witnesses
        .update_values(|_, witness| std::sync::Arc::make_mut(witness).conditions.clear());

    state.carry_guarantee(child.clone(), live.clone());
    state.trusted_assumptions = ExecutionAssumptions::from([(live, true)]);

    assert!(state.owns_witness(&child));
}
#[test]
fn retiring_a_carrier_revokes_its_unobserved_guarantee_but_keeps_moved_children() {
    let child = input(1);

    let owner = ExecutionCondition::constructed(
        input(0),
        [(
            bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0)),
            child.clone(),
        )]
        .into(),
    );

    let owner_condition = input(20);
    let child_condition = input(21);
    let mut state = ExecutionState::default();

    state.carry_guarantee(owner.clone(), owner_condition.clone());
    state.carry_guarantee(child.clone(), child_condition.clone());

    state.trusted_assumptions.extend([
        (owner_condition.clone(), true),
        (child_condition.clone(), true),
    ]);

    state.retire_trusted_values([owner.clone()], BTreeSet::from([child.clone()]));

    assert!(state.witnesses.get(&owner).is_none_or(|witness| witness.conditions.is_empty()));

    assert!(state.owns_witness(&child));
    assert!(!state.trusted_assumptions.contains(&(owner_condition, true)));
    assert!(state.trusted_assumptions.contains(&(child_condition, true)));
}
#[test]
fn retiring_a_temporary_loan_preserves_only_unchanged_referent_facts() {
    let owner = input(0);
    let field = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0));
    let marker = owner.clone().project(field);

    let view = |contents| {
        ExecutionCondition::reference_value(
            owner.clone().borrowed(),
            ExecutionCondition::constructed(input(2), [(field, contents)].into()),
        )
    };

    let before = view(marker.clone().borrowed());
    let temporary = ExecutionCondition::constructed(input(1), [(field, before)].into());

    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");

    let condition = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
        crate::ExecutionConditionKind::Predicate(
            symbol.into(),
            crate::test_support::empty_substitution(symbol.into()),
            [marker.clone().borrowed()].into(),
        ),
    ))));

    for noise in [0, 256] {
        for unchanged in [true, false] {
            let mut retained = BTreeSet::from([view(if unchanged {
                marker.clone().borrowed()
            } else {
                input(3).borrowed()
            })]);

            retained.extend((100..100 + noise).map(|ordinal| {
                let owner = input(ordinal);

                ExecutionCondition::reference_value(owner.clone().borrowed(), owner)
            }));

            let mut state = ExecutionState::default();

            state.carry_guarantee(owner.clone().borrowed(), condition.clone());
            state.trusted_assumptions.insert((condition.clone(), true));
            state.retire_trusted_values([temporary.clone()], &retained);

            assert_eq!(state.trusted_assumptions.contains(&(condition.clone(), true)), unchanged);

            assert!(!crate::execution_guarantees::RetainedSnapshots::from(&retained).retains_owner(&marker));
        }
    }

    let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 2);

    let epoch = |expression: bray_bound_tree::BoundExpressionId| {
        ExecutionCondition::post_state(bray_bound_tree::StorageMutation::Operation(expression.into()), owner.clone())
    };

    let previous = epoch(expressions[0]);
    let marker = previous.clone().project(field);

    let claim =
        ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::predicate(
            symbol.into(),
            crate::test_support::empty_substitution(symbol.into()),
            vec![marker.clone().borrowed()],
        ))));

    for unchanged in [true, false] {
        let current = epoch(expressions[1]);

        let contents = if unchanged {
            marker.clone()
        } else {
            current.clone().project(field)
        };

        let current = ExecutionCondition::owned_value(
            owner.clone(),
            ExecutionCondition::constructed(current, [(field, contents)].into()),
        );

        let retained = BTreeSet::from([current.clone()]);
        let snapshots = crate::execution_guarantees::RetainedSnapshots::from(&retained);
        let mut state = ExecutionState::default();

        assert_eq!(snapshots.retains_contents(&marker.clone().borrowed()), unchanged);

        assert!(!snapshots.retains_owner(&marker.clone().borrowed()));
        state.carry_guarantee(marker.clone(), claim.clone());
        state.trusted_assumptions.insert((claim.clone(), true));
        state.retire_trusted_values([previous.clone().borrowed()], &retained);

        assert_eq!(state.trusted_assumptions.contains(&(claim.clone(), true)), unchanged);

        state.invalidate_trusted(&current);
        assert!(!state.trusted_assumptions.contains(&(claim.clone(), true)));
    }

    let before = ExecutionCondition::owned_value(owner.clone(), ExecutionCondition::boolean(false));

    let current = ExecutionCondition::owned_value(owner.clone(), ExecutionCondition::boolean(true));

    let other = ExecutionCondition::owned_value(input(4), ExecutionCondition::boolean(true));

    let temporary = ExecutionCondition::constructed(input(1), [(field, before.clone().borrowed())].into());

    let retained = BTreeSet::from([current.clone()]);

    let borrowed_slot = ExecutionCondition::reference_value(input(5).borrowed(), current.clone().borrowed());

    assert!(!crate::execution_guarantees::RetainedSnapshots::from(&retained).retains_contents(&borrowed_slot));

    assert!(
        !crate::execution_guarantees::RetainedSnapshots::from(&retained).retains_owner(&current.clone().borrowed())
    );

    for (observed, retained, valid) in [
        (current.clone(), current.clone(), true),
        (before, current.clone(), false),
        (current, other, false),
    ] {
        let condition = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(
            ExecutionCondition::new(crate::ExecutionConditionKind::Predicate(
                symbol.into(),
                crate::test_support::empty_substitution(symbol.into()),
                [observed.clone().borrowed()].into(),
            )),
        )));

        let mut state = ExecutionState::default();

        state.carry_guarantee(observed, condition.clone());
        state.trusted_assumptions.insert((condition.clone(), true));
        state.retire_trusted_values([temporary.clone()], BTreeSet::from([retained]));

        assert_eq!(
            state.trusted_assumptions.contains(&(condition, true)),
            valid,
            "retirement must compare the established fact with the surviving owner"
        );
    }
}
