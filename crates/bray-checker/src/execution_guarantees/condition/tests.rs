use super::ExecutionCondition;

use crate::ValueName;
use bray_bound_tree::StorageProjection;
use bray_symbols::SymbolOrdinal;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[test]
fn a_shared_snapshot_reached_again_through_a_loan_still_observes_live_storage() {
    let referent = Arc::new(ExecutionCondition::new(crate::ExecutionConditionKind::Input(
        ValueName::argument(SymbolOrdinal::new(0)),
    )));

    let owned = ExecutionCondition::new(crate::ExecutionConditionKind::Observation {
        owner: Arc::new(ExecutionCondition::new(crate::ExecutionConditionKind::Input(
            ValueName::argument(SymbolOrdinal::new(1)),
        ))),
        contents: Arc::clone(&referent),
        kind: super::ExecutionObservationKind::Owned,
    });

    // The owned contents are inspected first. The same node is live through the other edge.
    let condition = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
        bray_bound_tree::BoundOperator::LogicalAnd,
        vec![
            ExecutionCondition::new(crate::ExecutionConditionKind::Borrowed(Arc::clone(&referent))),
            owned,
        ]
        .into(),
    ));

    assert!(condition.observes_live_where(|value| value == referent.as_ref(), |_| false));
}

#[test]
fn retained_disjunctions_reject_only_incompatible_branches() {
    use bray_bound_tree::BoundOperator;

    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let variant = |ordinal| bray_symbols::UnionVariantSymbolId::from_symbol_id(bray_symbols::SymbolId::new(ordinal));
    let first = input(0).matches_variant(variant(910));
    let second = input(0).matches_variant(variant(911));
    let third = input(0).matches_variant(variant(912));
    let alternative = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![first.clone(), second.clone()]);
    let assumptions = BTreeSet::from([(alternative, true)]);

    let can_assume = |condition: &ExecutionCondition, value: bool, facts: &BTreeSet<(ExecutionCondition, bool)>| {
        condition.prove_trusted(&BTreeSet::new(), facts) != Some(!value)
    };

    assert!(can_assume(&first, true, &assumptions));
    assert!(can_assume(&second, true, &assumptions));
    assert!(!can_assume(&third, true, &assumptions));
    assert!(can_assume(&third, false, &assumptions));
    assert!(can_assume(&input(1).matches_variant(variant(912)), true, &assumptions));
    assert!(can_assume(&ExecutionCondition::unknown(), true, &assumptions));
    assert!(can_assume(&ExecutionCondition::unknown(), false, &assumptions));

    let unavailable = ExecutionCondition::operation(
        BoundOperator::LogicalAnd,
        vec![
            ExecutionCondition::operation(BoundOperator::LogicalNot, vec![first.clone()]),
            ExecutionCondition::operation(BoundOperator::LogicalNot, vec![second.clone()]),
        ],
    );

    let assumptions = BTreeSet::from([(unavailable, false)]);

    assert!(can_assume(&first, true, &assumptions));
    assert!(!can_assume(&third, true, &assumptions));

    let qualified = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(1))));
    let untrusted_alternative = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![input(0), qualified]);
    let assumptions = BTreeSet::from([(untrusted_alternative, true), (input(0), false)]);

    assert!(can_assume(&input(1), true, &assumptions));

    assert!(
        can_assume(&input(1), false, &assumptions),
        "ordinary qualified clauses cannot establish their predicate's truth"
    );
}

#[test]
fn projecting_a_stored_reference_preserves_its_independent_referent() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let field = bray_symbols::StructFieldSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let physical = bray_bound_tree::StorageProjection::ProductField(field);
    let logical = StorageProjection::ProductField(field);

    for selected in [
        input(1).borrowed(),
        ExecutionCondition::reference_value(input(2).borrowed(), input(1)),
    ] {
        let contents = ExecutionCondition::constructed(input(0), Arc::from([(physical, selected.clone())]));
        let container = ExecutionCondition::reference_value(input(0).borrowed(), contents);

        assert_eq!(container.clone().project(physical), selected);
        assert_eq!(container.project(logical), selected);

        assert_eq!(
            selected.ownership_identity().map(|(kind, _)| kind),
            Some(crate::execution_guarantees::ExecutionObservationKind::Reference)
        );
    }

    let owned = ExecutionCondition::constructed(input(0), Arc::from([(physical, input(1))]));
    let view = ExecutionCondition::reference_value(input(0).borrowed(), owned);

    assert_eq!(
        view.project(logical).ownership_identity().map(|(kind, _)| kind),
        Some(crate::execution_guarantees::ExecutionObservationKind::Reference)
    );

    let scalar = ExecutionCondition::scalar_observation(input(3), input(1));
    let contents = ExecutionCondition::constructed(input(0), Arc::from([(physical, scalar)]));
    let view = ExecutionCondition::reference_value(input(0).borrowed(), contents);
    let projected = view.project(logical);

    assert_eq!(
        projected.observation_kind(),
        Some(crate::execution_guarantees::ExecutionObservationKind::Scalar)
    );

    assert_eq!(projected.copied_value(), &input(1));
    assert_ne!(projected.borrowed().owner_identity(), input(1).borrowed().owner_identity());
}

#[test]
fn predicate_substitution_distinguishes_value_reads_from_explicit_loans() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let field = bray_symbols::StructFieldSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let projection = StorageProjection::ProductField(field);
    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(901));
    let callable = crate::test_support::callable_instance(definition.into());
    let predicate = bray_symbols::PredicateSymbolId::from_symbol_id(bray_symbols::SymbolId::new(902));
    let field_value = input(0).project(projection);

    let condition = ExecutionCondition::predicate(
        predicate.into(),
        callable.substitution(),
        vec![field_value.clone(), field_value.borrowed()],
    );

    let arguments = BTreeMap::from([(ValueName::argument(SymbolOrdinal::new(0)), input(1).borrowed())]);

    let instantiated = condition.substitute(
        &|name| name.value_in(&arguments).expect("test substitution binds the input"),
        &ExecutionCondition::unknown(),
    );

    let expected = input(1).project(projection);

    assert_eq!(
        instantiated,
        ExecutionCondition::predicate(
            predicate.into(),
            callable.substitution(),
            vec![expected.clone(), expected.borrowed()]
        )
    );

    let condition =
        ExecutionCondition::predicate(predicate.into(), callable.substitution(), vec![input(0), input(0).borrowed()]);

    let copied = ExecutionCondition::scalar_observation(input(2), input(1).borrowed());

    let instantiated = condition.substitute(&|_| copied.clone(), &ExecutionCondition::unknown());

    assert_eq!(
        instantiated,
        ExecutionCondition::predicate(predicate.into(), callable.substitution(), vec![input(1), copied.borrowed()])
    );
}

#[test]
fn arithmetic_and_const_calls_read_the_same_current_scalar_value() {
    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let callable = crate::test_support::callable_instance(definition.into());

    let value =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let identity =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    let copied = ExecutionCondition::scalar_observation(identity.clone(), value.clone());
    let loan = ExecutionCondition::reference_value(identity.borrowed(), copied.clone());

    for observed in [copied, loan, value.clone().borrowed()] {
        for operator in [
            bray_bound_tree::BoundOperator::Add,
            bray_bound_tree::BoundOperator::Subtract,
            bray_bound_tree::BoundOperator::LessEqual,
        ] {
            assert_eq!(
                ExecutionCondition::operation(operator, vec![observed.clone(), value.clone()]),
                ExecutionCondition::operation(operator, vec![value.clone(), value.clone()])
            );
        }

        assert_eq!(
            ExecutionCondition::call(callable, None, [], vec![observed], None),
            ExecutionCondition::call(callable, None, [], vec![value.clone()], None)
        );
    }
}

#[test]
fn changed_contents_do_not_reuse_unlisted_components_from_carrier_identity() {
    let identity =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let contents = ExecutionCondition::result();
    let first = StorageProjection::TupleElement(SymbolOrdinal::new(0));

    let marker =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    let value = ExecutionCondition::owned_value(
        identity.clone(),
        ExecutionCondition::constructed(
            contents.clone(),
            [(
                bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(1)),
                marker.clone(),
            )]
            .into(),
        ),
    );

    assert_eq!(value.owner_identity(), &identity);

    assert_eq!(value.clone().project(first), contents.clone().project(first));

    assert_eq!(
        value.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(1))),
        marker
    );

    assert_eq!(
        value.project(StorageProjection::NullableValue).project(first),
        contents.project(StorageProjection::NullableValue).project(first)
    );
}

#[test]
fn partial_aggregate_snapshots_keep_unlisted_component_identity() {
    let root =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let first = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0));
    let second = StorageProjection::TupleElement(SymbolOrdinal::new(1));

    let value = ExecutionCondition::constructed(root.clone(), [(first, ExecutionCondition::unknown())].into());

    assert_eq!(value.clone().project(first), ExecutionCondition::unknown());
    assert_eq!(value.project(second), root.project(second));
}

#[test]
fn qualified_unknown_conditions_cannot_be_assumed_or_proven() {
    for condition in [
        ExecutionCondition::unknown(),
        ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::unknown()))),
        ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
            condition: Arc::new(ExecutionCondition::unknown()),
            captured: true,
        }),
    ] {
        let mut facts = BTreeSet::new();

        condition.clone().assume(true, &mut facts);
        assert!(facts.is_empty());

        // Even a supplied set containing a recovery term cannot turn it into evidence.
        facts.insert((condition.clone(), true));
        assert_eq!(condition.prove_trusted(&facts, &BTreeSet::new()), None);

        assert_eq!(condition.prove(&facts), None);
    }
}

#[test]
fn predicate_observations_read_nested_reference_context_without_changing_carriers() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let owner = input(0);
    let data = ExecutionCondition::boolean(true);

    let nested = |contents| {
        ExecutionCondition::constructed(
            input(2),
            [(
                bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0)),
                ExecutionCondition::reference_value(owner.clone(), contents),
            )]
            .into(),
        )
    };

    let direct = nested(data.clone());
    let same = nested(ExecutionCondition::owned_value(owner.clone(), data.clone()));
    let different = nested(ExecutionCondition::owned_value(input(1), data));

    assert_ne!(direct, same);
    assert_eq!(direct.predicate_observation(), same.predicate_observation());
    assert_ne!(direct.predicate_observation(), different.predicate_observation());
}

#[test]
fn boolean_proofs_keep_decisive_operands_without_equating_unknowns() {
    use bray_bound_tree::BoundOperator;

    for left in [None, Some(false), Some(true)] {
        for right in [None, Some(false), Some(true)] {
            for operator in [BoundOperator::LogicalAnd, BoundOperator::LogicalOr] {
                let condition = ExecutionCondition::operation(
                    operator,
                    vec![
                        left.map_or(ExecutionCondition::unknown(), ExecutionCondition::boolean),
                        right.map_or(ExecutionCondition::unknown(), ExecutionCondition::boolean),
                    ],
                );

                let decisive = operator == BoundOperator::LogicalOr;

                let expected = if left == Some(decisive) || right == Some(decisive) {
                    Some(decisive)
                } else if left.is_some() && right.is_some() {
                    Some(!decisive)
                } else {
                    None
                };

                let facts = BTreeSet::new();

                assert_eq!(condition.prove(&facts), expected);

                assert_eq!(condition.prove_trusted(&facts, &facts), expected);
            }
        }
    }

    let known =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let (unit, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 2);

    let mut storage = bray_bound_tree::StoragePlanBuilder::new(unit.unit(), unit.key().kind());

    let captured = expressions
        .iter()
        .map(|expression| {
            let slot = storage
                .push_identity(bray_bound_tree::StorageIdentity::Temporary(*expression))
                .expect("captured Boolean value retains its planned coordinates");

            known.clone().captured_value(bray_bound_tree::StorageCapturedValue::new(
                bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slot)),
                Default::default(),
            ))
        })
        .collect::<Vec<_>>();

    for truth in [false, true] {
        let mut facts = BTreeSet::new();

        captured[0].clone().assume(truth, &mut facts);

        for value in [&known, &captured[0], &captured[1]] {
            assert_eq!(
                value.prove(&facts),
                Some(truth),
                "physical capture coordinates do not change the same Boolean data"
            );
        }
    }

    for (operator, truth) in [
        (BoundOperator::LogicalOr, true),
        (BoundOperator::LogicalAnd, false),
    ] {
        let other =
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

        let decisive = ExecutionCondition::operation(operator, vec![known.clone(), other]);
        let evidence = BTreeSet::from([(known.clone(), truth)]);

        assert_eq!(decisive.prove(&evidence), Some(truth));
        assert_eq!(decisive.prove_trusted(&evidence, &evidence), Some(truth));

        let condition = ExecutionCondition::operation(operator, vec![ExecutionCondition::unknown(), known.clone()]);

        let mut facts = BTreeSet::new();

        condition.clone().assume(truth, &mut facts);
        assert!(facts.is_empty());
        facts.insert((condition.clone(), truth));

        assert_eq!(condition.prove(&facts), None);

        assert_eq!(condition.prove_trusted(&facts, &facts), None);
    }
}

#[test]
fn anonymous_aggregate_contents_do_not_establish_an_observation_identity() {
    let anonymous = ExecutionCondition::constructed(
        ExecutionCondition::unknown(),
        [(
            bray_bound_tree::StorageProjection::OwnedTarget,
            ExecutionCondition::boolean(true),
        )]
        .into(),
    );

    let changed = ExecutionCondition::constructed(
        anonymous.clone(),
        [(
            bray_bound_tree::StorageProjection::OwnedTarget,
            ExecutionCondition::boolean(false),
        )]
        .into(),
    );

    assert_eq!(anonymous.owner_identity(), changed.owner_identity());

    assert_eq!(
        anonymous.owner_identity(),
        &ExecutionCondition::unknown(),
        "anonymous contents cannot become a substitute for missing backing identity"
    );

    assert!(anonymous.owner_identity().observation_path().is_none());
    assert!(changed.owner_identity().observation_path().is_none());
}

#[test]
fn ordinary_compound_evidence_cannot_supply_a_trusted_occurrence() {
    let left =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let right =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    for qualified in [false, true] {
        let right = if qualified {
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(right.clone())))
        } else {
            right.clone()
        };

        let condition =
            ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalOr, vec![left.clone(), right]);

        let ordinary = BTreeSet::from([(condition.clone(), true)]);

        assert_eq!(
            condition.prove_trusted(&BTreeSet::new(), &ordinary),
            (!qualified).then_some(true)
        );
    }
}

#[test]
fn captured_value_evidence_matches_unwrapped_proof_inputs() {
    let input =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let captured = ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
        condition: Arc::new(input.clone()),
        captured: true,
    });

    for value in [true, false] {
        let mut assumptions = BTreeSet::new();

        captured.clone().assume(value, &mut assumptions);

        assert_eq!(assumptions, BTreeSet::from([(input.clone(), value)]));

        assert_eq!(captured.prove(&assumptions), Some(value));
    }
}

#[test]
fn entry_evidence_preserves_authority_and_live_observation_boundaries() {
    let input =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    for (condition, captured) in [
        (input.clone(), false),
        (
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input.clone()))),
            true,
        ),
        (
            ExecutionCondition::new(crate::ExecutionConditionKind::Borrowed(Arc::new(input.clone()))),
            true,
        ),
    ] {
        let entry = ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
            condition: Arc::new(condition.clone()),
            captured,
        });

        let mut assumptions = BTreeSet::new();

        entry.clone().assume(true, &mut assumptions);

        assert_eq!(assumptions, BTreeSet::from([(entry, true)]));

        assert_eq!(condition.prove(&assumptions), None);
    }
}

#[test]
fn boolean_constants_normalize_symbolic_completion_implications() {
    use bray_bound_tree::BoundOperator;

    let subject = ExecutionCondition::result();

    for (operator, identity, absorbing) in [
        (BoundOperator::LogicalAnd, true, false),
        (BoundOperator::LogicalOr, false, true),
    ] {
        for reversed in [false, true] {
            let mut operands = vec![subject.clone(), ExecutionCondition::boolean(identity)];

            if reversed {
                operands.reverse();
            }

            assert_eq!(ExecutionCondition::operation(operator, operands), subject);

            let mut operands = vec![subject.clone(), ExecutionCondition::boolean(absorbing)];

            if reversed {
                operands.reverse();
            }

            assert_eq!(
                ExecutionCondition::operation(operator, operands),
                ExecutionCondition::boolean(absorbing)
            );
        }
    }
}
