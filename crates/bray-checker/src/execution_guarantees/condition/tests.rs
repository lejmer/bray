use super::ExecutionCondition;

use crate::{ExecutionPlace, ValueName};
use bray_bound_tree::StorageProjection;
use bray_symbols::SymbolOrdinal;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

fn guard_facts(values: &BTreeMap<ExecutionCondition, ExecutionCondition>) -> super::substitution::GuardSubstitution {
    super::substitution::GuardSubstitution::new(values.iter().map(|(before, after)| (before, after.clone())))
}

#[test]
fn nonidentity_rewrites_keep_unchanged_structure_and_selected_subtrees_shared() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let claim = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(1))));

    let choice =
        ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalOr, vec![input(0), claim.clone()]);

    let unrelated = BTreeMap::from([(input(99), ExecutionCondition::boolean(false))]);

    let crate::ExecutionConditionKind::Operation(_, operands) = choice.kind() else {
        unreachable!();
    };

    for unchanged in [
        choice.with_snapshots(&unrelated),
        guard_facts(&unrelated).apply(&choice),
        choice.with_equalities(&unrelated),
        choice.with_joined_values(&unrelated, &unrelated),
        choice.pointer_observations(&BTreeMap::new()),
        choice.capture_entry(
            &|name| ExecutionCondition::new(crate::ExecutionConditionKind::Input(name.clone())),
            &BTreeSet::new(),
            &BTreeSet::new(),
        ),
    ] {
        assert_eq!(unchanged, choice);

        let crate::ExecutionConditionKind::Operation(_, current) = unchanged.kind() else {
            unreachable!();
        };

        assert!(
            std::ptr::eq(operands.as_ref(), current.as_ref()),
            "unrelated rewriting must retain the existing operand forest"
        );
    }

    let selected = BTreeMap::from([(input(0), ExecutionCondition::boolean(false))]);

    let crate::ExecutionConditionKind::Trusted(original) = claim.kind() else {
        unreachable!();
    };

    for rewritten in [
        choice.with_snapshots(&selected),
        guard_facts(&selected).apply(&choice),
        choice.with_equalities(&selected),
        choice.with_joined_values(&selected, &selected),
    ] {
        assert_eq!(rewritten, claim);

        let crate::ExecutionConditionKind::Trusted(current) = rewritten.kind() else {
            unreachable!();
        };

        assert!(
            Arc::ptr_eq(original, current),
            "normalization must keep the selected unchanged claim shared"
        );
    }
}

#[test]
fn many_equalities_never_replace_unknown_values() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    for count in 1..300 {
        let facts: BTreeSet<_> = (1..=count)
            .map(|ordinal| {
                (
                    ExecutionCondition::operation(
                        bray_bound_tree::BoundOperator::Equal,
                        vec![input(0), input(ordinal)],
                    ),
                    true,
                )
            })
            .collect();

        let equalities = ExecutionCondition::equalities(facts.iter(), None);

        assert_eq!(
            ExecutionCondition::unknown().with_equalities(&equalities),
            ExecutionCondition::unknown(),
            "{count}"
        );

        let representative = input(0).with_equalities(&equalities);

        for ordinal in 1..=count {
            assert_eq!(input(ordinal).with_equalities(&equalities), representative, "{count}");
        }
    }
}

#[test]
fn observation_walks_visit_shared_nodes_without_expanding_the_tree() {
    use bray_bound_tree::BoundOperator::LogicalAnd;
    use std::cell::Cell;

    let mut condition = ExecutionCondition::boolean(false);

    for _ in 0..12 {
        condition = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
            LogicalAnd,
            vec![condition.clone(), condition].into(),
        ));
    }

    assert!(condition.observations().count() <= 25);

    let visits = Cell::new(0);

    assert!(condition.observes_only(|_| {
        visits.set(visits.get() + 1);
        false
    }));

    assert!(visits.get() <= 25, "stable-value queries scale with the shared graph");
    visits.set(0);

    assert!(!condition.observes_live_where(
        |_| true,
        |_| {
            visits.set(visits.get() + 1);
            false
        }
    ));

    assert!(visits.get() <= 25, "live-value queries scale with the shared graph");

    for depth in [4, 12, 20] {
        let roots = std::iter::successors(Some(ExecutionCondition::boolean(false)), |previous| {
            Some(ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
                LogicalAnd,
                vec![previous.clone(), previous.clone()].into(),
            )))
        })
        .take(depth + 1)
        .collect::<Vec<_>>();

        visits.set(0);

        let query = super::observations::memoize_observations(
            |_| {
                visits.set(visits.get() + 1);

                false
            },
            |_| false,
        );

        for root in &roots {
            assert!(!query(root));
        }

        assert_eq!(
            visits.get(),
            depth + 1,
            "shared subtrees are evaluated once across growing roots"
        );
    }

    let pruned =
        super::observations::memoize_observations(|_| panic!("excluded subtrees must not be inspected"), |_| true);

    assert!(!pruned(&condition));

    let selected = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
        LogicalAnd,
        vec![
            ExecutionCondition::unknown(),
            ExecutionCondition::boolean(true),
        ]
        .into(),
    ));

    let short_circuit = super::observations::memoize_observations(
        |value| {
            assert!(!value.is_unknown(), "a successful right child must skip the left child");

            matches!(value.kind(), crate::ExecutionConditionKind::Boolean(true))
        },
        |_| false,
    );

    assert!(short_circuit(&selected));

    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let owned = || {
        let mut value = input(0);

        for _ in 0..18 {
            value = ExecutionCondition::new(crate::ExecutionConditionKind::Constructed(
                Arc::new(input(0)),
                Arc::from([
                    (
                        bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0)),
                        value.clone(),
                    ),
                    (bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(1)), value),
                ]),
            ));
        }

        value
    };

    let snapshots = [1, 2]
        .into_iter()
        .map(|ordinal| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Observation {
                owner: Arc::new(input(ordinal)),
                contents: Arc::new(owned()),
                kind: super::ExecutionObservationKind::Owned,
            })
        })
        .collect();

    assert!(
        !crate::execution_guarantees::RetainedSnapshots::from(&snapshots).retains_owner(&input(99)),
        "separately allocated equal DAGs must not expand into structural comparison trees"
    );
}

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
fn identity_substitutions_preserve_the_existing_shared_value_and_qualifiers() {
    use bray_bound_tree::BoundOperator::{LogicalAnd, LogicalOr};

    let mut value = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
        crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))),
    ))));

    // Shared repeated subexpressions are one existing value, regardless of expanded tree size.
    for index in 0..9 {
        value = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
            if index % 2 == 0 {
                LogicalAnd
            } else {
                LogicalOr
            },
            vec![value.clone(), value].into(),
        ));
    }

    let crate::ExecutionConditionKind::Operation(_, original) = value.kind() else {
        unreachable!();
    };

    let unrelated = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(
        SymbolOrdinal::new(99),
    )));

    for replacements in [
        BTreeMap::new(),
        BTreeMap::from([(unrelated.clone(), unrelated)]),
    ] {
        for unchanged in [
            value.with_snapshots(&replacements),
            guard_facts(&replacements).apply(&value),
            value.with_equalities(&replacements),
            value.with_joined_values(&replacements, &replacements),
        ] {
            let crate::ExecutionConditionKind::Operation(_, operands) = unchanged.kind() else {
                panic!("an identity substitution cannot erase an existing qualified value");
            };

            assert!(std::ptr::eq(original.as_ref(), operands.as_ref()));
        }
    }
}

#[test]
fn observed_storage_bindings_read_the_same_current_value_as_their_producer() {
    use bray_bound_tree::{
        BoundUnitId, BoundUnitKind, StorageAccess, StorageAccessRoot, StorageBinding, StorageBindingTarget,
        StorageIdentity, StoragePlanBuilder,
    };

    use bray_symbols::{
        LocalScopeBoundary, LocalSymbolRegionId, LocalSymbolRegionKey, LocalSymbolRegionRole,
        LocalSymbolSnapshotBuilder, SymbolName,
    };

    let (unit, expressions) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

    let syntax = unit.key().source().syntax();

    let key = LocalSymbolRegionKey::try_new(
        unit.key().declared_owner().clone(),
        LocalSymbolRegionRole::CallableBody,
        [syntax],
        None,
    )
    .expect("local region key");

    let mut symbols = LocalSymbolSnapshotBuilder::new(LocalSymbolRegionId::new(unit.unit().raw()), key);

    let scope = symbols
        .push_scope(None, LocalScopeBoundary::Root, syntax, syntax.full_range().start())
        .expect("root scope");

    let binding = symbols
        .push_binding(
            scope,
            SymbolName::try_new("entered").expect("binding name"),
            [syntax],
            None,
            false,
        )
        .expect("observed binding");

    let mut builder = StoragePlanBuilder::new(unit.unit(), BoundUnitKind::CallableBody);

    let identity = builder
        .push_identity(StorageIdentity::Temporary(expressions[0]))
        .expect("produced storage");

    let access = builder
        .push_access(StorageAccess::new(
            StorageAccessRoot::Storage(identity),
            [],
            crate::test_support::error_type(),
            unit.key().source(),
            false,
        ))
        .expect("whole produced value");

    builder
        .bind(StorageBindingTarget::Local(binding), StorageBinding::Access(access))
        .expect("observed alias");

    let storage = builder.finish();
    let produced = ExecutionPlace::storage_identity(&storage, identity).expect("producer's current place");

    let observed =
        ExecutionPlace::binding(&storage, StorageBindingTarget::Local(binding)).expect("binding's current place");

    let field = bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0));

    let value = ExecutionCondition::constructed(
        ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0])),
        [(field, ExecutionCondition::boolean(true))].into(),
    );

    let current = BTreeMap::from([(produced, value)]);

    assert_eq!(
        observed.value_in(&current).map(|value| value.project(field)),
        Some(ExecutionCondition::boolean(true)),
        "an observed name reads its producer's actual current tree"
    );
}

#[test]
fn snapshot_substitution_keeps_one_current_component_overlay() {
    let input = |id| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            id,
        ))))
    };

    let field = |id| bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(id));

    let source = ExecutionCondition::constructed(
        input(0),
        [
            (field(0), ExecutionCondition::boolean(true)),
            (field(1), input(1)),
        ]
        .into(),
    );

    let joined = ExecutionCondition::constructed(
        input(0),
        [
            (field(0), ExecutionCondition::boolean(true)),
            (field(1), input(2)),
        ]
        .into(),
    );

    let snapshots = BTreeMap::from([(input(0), source.clone()), (input(2), input(1))]);

    assert_eq!(
        joined.with_snapshots(&snapshots),
        source,
        "a predecessor snapshot replaces the current overlay without retaining nested copies"
    );

    assert_eq!(joined.borrowed().with_snapshots(&snapshots), source.clone().borrowed());

    let changed =
        ExecutionCondition::constructed(source.clone(), [(field(1), ExecutionCondition::boolean(false))].into());

    let expected = ExecutionCondition::constructed(
        input(0),
        [
            (field(0), ExecutionCondition::boolean(true)),
            (field(1), ExecutionCondition::boolean(false)),
        ]
        .into(),
    );

    assert_eq!(
        changed, expected,
        "the outer overlay replaces overwritten contents and keeps untouched siblings"
    );

    assert_eq!(
        ExecutionCondition::constructed(source.borrowed(), [(field(1), ExecutionCondition::boolean(false))].into()),
        expected.borrowed(),
        "overlay composition preserves reference capability without acquiring ownership"
    );
}

#[test]
fn predicate_reference_arguments_keep_referents_owners_and_changed_contents_distinct() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let predicate = bray_symbols::PredicateSymbolId::from_symbol_id(bray_symbols::SymbolId::new(950));
    let substitution = crate::test_support::empty_substitution(predicate.into());
    let condition = |value| ExecutionCondition::predicate(predicate.into(), substitution, vec![value]);
    let contents = ExecutionCondition::owned_value(input(0), input(1));
    let loan = |ordinal, value| ExecutionCondition::reference_value(input(ordinal).borrowed(), value);

    assert_eq!(condition(loan(2, contents.clone())), condition(contents.clone().borrowed()));
    assert_eq!(condition(loan(2, contents.clone())), condition(loan(3, contents.clone())));

    assert_ne!(
        condition(loan(2, contents.clone())),
        condition(loan(2, ExecutionCondition::owned_value(input(4), input(1))))
    );

    assert_ne!(
        condition(loan(2, contents)),
        condition(loan(2, ExecutionCondition::owned_value(input(0), input(5))))
    );

    let copied = |ordinal| ExecutionCondition::scalar_observation(input(ordinal), ExecutionCondition::boolean(true));

    assert_ne!(condition(loan(2, copied(6))), condition(loan(2, copied(7))));

    let nested = loan(3, loan(2, ExecutionCondition::owned_value(input(0), input(1))));
    let replacement = loan(4, input(5));

    assert_eq!(
        nested.with_referent(replacement.clone()).current_referent(),
        Some(&replacement),
        "updating one reference layer retains the inner loan without transferring its old pointee's ownership"
    );

    let contents = ExecutionCondition::constructed(input(0), [].into());

    assert_eq!(
        condition(loan(2, ExecutionCondition::scalar_observation(input(0), contents.clone()))),
        condition(loan(2, contents.clone())),
        "a same-owner copy view has no separate reached version"
    );

    assert_ne!(
        condition(loan(2, ExecutionCondition::scalar_observation(input(4), contents.clone()))),
        condition(loan(2, contents)),
        "an independent copy context remains a different storage observation"
    );

    let (unit, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 2);

    let mut storage = bray_bound_tree::StoragePlanBuilder::new(unit.unit(), unit.key().kind());

    let slots = expressions
        .iter()
        .map(|expression| {
            storage
                .push_identity(bray_bound_tree::StorageIdentity::Temporary(*expression))
                .expect("captured test value has planned storage")
        })
        .collect::<Vec<_>>();

    let captured = |slot: usize| {
        input(0).captured_value(bray_bound_tree::StorageCapturedValue::new(
            bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slots[slot])),
            bray_bound_tree::StorageCapturedTransition::default(),
        ))
    };

    assert_ne!(
        captured(0),
        captured(1),
        "storage propagation retains its actual snapshot coordinates"
    );

    assert_eq!(
        condition(captured(0).borrowed()),
        condition(input(0).borrowed()),
        "a physical capture does not change the same observed predicate argument"
    );

    assert_eq!(condition(captured(0).borrowed()), condition(captured(1).borrowed()));

    let index = bray_symbols::SymbolOrdinal::new(0);

    let aggregate = ExecutionCondition::constructed(
        input(1),
        [(bray_bound_tree::StorageProjection::TupleElement(index), captured(0))].into(),
    )
    .captured_value(captured(1).captured_storage().expect("test value captures storage").clone());

    let selected = ExecutionCondition::new(crate::ExecutionConditionKind::Projection(
        bray_bound_tree::StorageProjection::TupleElement(index),
        Arc::new(aggregate),
    ));

    let selected = ExecutionCondition::new(crate::ExecutionConditionKind::Borrowed(Arc::new(selected)));

    assert_eq!(
        condition(selected),
        condition(input(0).borrowed()),
        "a delayed projection cannot introduce hidden physical metadata into proof data"
    );

    let root =
        ExecutionCondition::post_state(bray_bound_tree::StorageMutation::Operation(expressions[0].into()), input(1));

    let field = bray_bound_tree::StorageProjection::ProductField(bray_symbols::StructFieldSymbolId::from_symbol_id(
        bray_symbols::SymbolId::new(951),
    ));

    let snapshot = captured(0).captured_storage().expect("test value captures storage").clone();
    let projected = root.clone().project(field).captured_value(snapshot.clone());
    let published = ExecutionCondition::constructed(root.clone(), [(field, projected.clone())].into());

    assert_eq!(published.clone().project(field), projected);
    assert_eq!(condition(published.borrowed()), condition(root.clone().borrowed()));

    let changed = ExecutionCondition::constructed(
        root.clone(),
        [(field, ExecutionCondition::boolean(false).captured_value(snapshot))].into(),
    );

    assert_ne!(condition(changed.borrowed()), condition(root.borrowed()));

    let fields = (0..=ExecutionCondition::WORK_LIMIT)
        .map(|ordinal| {
            let ordinal = SymbolOrdinal::new(u32::try_from(ordinal).expect("fixture ordinal fits"));

            (bray_bound_tree::StorageProjection::TupleElement(ordinal), input(ordinal.raw()))
        })
        .collect::<Vec<_>>();

    let expected = ExecutionCondition::constructed(input(1), fields.clone().into());
    let snapshot = captured(0).captured_storage().expect("test value captures storage").clone();

    let observed = ExecutionCondition::owned_value(input(0), input(1)).captured_value(snapshot.clone());

    assert_eq!(ExecutionCondition::owned_value(input(0), observed.clone()), observed);

    assert_eq!(
        ExecutionCondition::owned_value(input(2), observed.clone()).owner_identity(),
        &input(2)
    );

    let copied = ExecutionCondition::scalar_observation(input(0), input(1)).captured_value(snapshot.clone());

    assert_eq!(ExecutionCondition::scalar_observation(input(0), copied.clone()), copied);
    assert_eq!(copied.storage_contents(), Some((&input(0), &input(1))));

    assert_eq!(
        ExecutionCondition::scalar_observation(input(2), copied.clone()).storage_contents(),
        Some((&input(2), &copied))
    );

    assert_eq!(copied.copied_value(), &copied, "copy transport retains the physical snapshot");

    let fresh_snapshot = captured(1).captured_storage().expect("test value captures storage").clone();
    let fresh = input(3).captured_value(fresh_snapshot.clone());

    for (previous, role) in [
        (observed, super::ExecutionObservationKind::Owned),
        (copied, super::ExecutionObservationKind::Scalar),
    ] {
        let loan = input(7).borrowed().with_referent(previous);
        let updated = loan.with_referent(fresh.clone());
        let reached = updated.current_referent().expect("the loan retains its reached data");

        assert_eq!(updated.owner_identity(), loan.owner_identity());
        assert_eq!(reached.owner_identity(), &input(0));
        assert_eq!(reached.observation_kind(), Some(role));
        assert_eq!(reached.computed_value(), &input(3));
        assert_eq!(reached.inline_captured_storage(), Some(&fresh_snapshot));
        assert_eq!(updated.with_referent(fresh.clone()), updated);
    }

    let large = ExecutionCondition::constructed(
        input(1),
        fields
            .into_iter()
            .map(|(field, value)| (field, value.captured_value(snapshot.clone())))
            .collect(),
    );

    assert_eq!(
        large.without_captured_storage(),
        expected,
        "metadata projection preserves every known field beyond the proof-work limit"
    );

    assert_eq!(
        ExecutionCondition::retiring_storage(&[(
            bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slots[1])),
            bray_bound_tree::StorageValueRetirement::Producer,
        )],)(&large),
        large,
        "retiring unrelated metadata cannot truncate logical data"
    );

    let captured_loan = input(0).borrowed().with_referent(captured(0));
    let updated = captured_loan.with_referent(captured(1));

    assert_eq!(
        updated.current_referent(),
        Some(&captured(1)),
        "publishing unchanged logical data still installs its current physical snapshot"
    );

    assert_eq!(
        updated.with_referent(captured(1)),
        updated,
        "publication of the same paired value stabilizes"
    );

    let callable = crate::test_support::callable_instance(
        bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(960)).into(),
    );

    let reference_type = crate::test_support::semantic_values()
        .intern_type(bray_symbols::TypeData::Borrow {
            kind: bray_symbols::BorrowKind::Shared,
            target: crate::test_support::error_type(),
        })
        .expect("checked reference type");

    let reference = super::ExecutionCallResult::new(crate::test_support::semantic_values(), reference_type);
    let computed = |returned| ExecutionCondition::call(callable, None, [], vec![input(0)], returned);

    assert_eq!(
        condition(loan(2, computed(Some(reference)))),
        condition(loan(3, computed(Some(reference))))
    );

    assert_ne!(condition(loan(2, computed(None))), condition(loan(3, computed(None))));
    assert_eq!(computed(Some(reference)).ownership_identity(), None);
    assert_eq!(computed(Some(reference)).borrowed().ownership_identity(), None);

    let symbolic = condition(loan(2, computed(Some(reference))));

    assert_eq!(
        symbolic.substitute(
            &|name| ExecutionCondition::new(crate::ExecutionConditionKind::Input(name.clone())),
            &ExecutionCondition::unknown()
        ),
        symbolic
    );

    assert!(condition(loan(2, ExecutionCondition::unknown())).is_unknown());
    assert!(condition(loan(3, ExecutionCondition::unknown())).is_unknown());

    let condition = condition(loan(2, input(0)));

    let crate::ExecutionConditionKind::Predicate(_, _, arguments) = condition.kind() else {
        unreachable!();
    };

    assert_eq!(
        arguments[0].ownership_identity().map(|(kind, _)| kind),
        Some(super::ExecutionObservationKind::Reference)
    );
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
fn retained_scalar_data_does_not_preserve_its_original_storage_loan_or_owner() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let data = input(0);
    let copied = ExecutionCondition::scalar_observation(input(1), data.clone());

    let mut stable =
        crate::execution_guarantees::ObservationSet::from_iter([copied.clone(), copied.clone().borrowed()]);

    let predicate = bray_symbols::PredicateSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let substitution = crate::test_support::empty_substitution(predicate.into());
    let condition = |value| ExecutionCondition::predicate(predicate.into(), substitution, vec![value]);

    assert!(stable.preserves(&data));
    assert!(!stable.contains(&data));
    assert!(condition(data.clone()).observes_only(|value| stable.preserves(value)));
    assert!(!condition(data.clone().borrowed()).observes_only(|value| stable.preserves(value)));
    assert!(condition(copied.clone().borrowed()).observes_only(|value| stable.preserves(value)));

    assert!(!crate::execution_guarantees::RetainedSnapshots::from(&BTreeSet::from([copied])).retains_owner(&data));

    let other = input(2);

    assert!(!stable.preserves(&other));
    stable.preserve_scalar_data(&ExecutionCondition::scalar_observation(input(3), other.clone()));

    assert!(
        stable.preserves(&other),
        "adding retained scalar data invalidates an earlier negative query"
    );

    assert!(
        !stable.contains(&other),
        "retained scalar data still grants no storage authority"
    );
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
fn spatial_extents_observe_copied_values_without_owning_them() {
    let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");
    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let callable = crate::test_support::callable_instance(definition.into());

    let pointer =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let count =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    let copied = ExecutionCondition::scalar_observation(
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(2)))),
        count.clone(),
    );

    let condition = |extent| {
        ExecutionCondition::predicate(predicate.into(), callable.substitution(), vec![pointer.clone(), extent])
    };

    let spatial = BTreeMap::from([(predicate.into(), &[0][..])]);

    assert_eq!(
        condition(copied.clone()).pointer_observations(&spatial),
        condition(count).pointer_observations(&spatial)
    );

    assert!(copied.ownership_identity().is_none());
}

#[test]
fn spatial_predicates_follow_copied_descriptors_without_copying_owner_authority() {
    let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");
    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let callable = crate::test_support::callable_instance(definition.into());

    let pointer =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let copy_identity =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    let copied = ExecutionCondition::scalar_observation(copy_identity.clone(), pointer.clone());
    let owned = ExecutionCondition::owned_value(copy_identity, pointer.clone());

    let count =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(2))));

    let condition =
        |value| ExecutionCondition::predicate(predicate.into(), callable.substitution(), vec![value, count.clone()]);

    let spatial = BTreeMap::from([(predicate.into(), &[0][..])]);

    for observed in [copied.clone(), owned.clone(), pointer.clone().borrowed()] {
        assert_eq!(
            condition(observed).pointer_observations(&spatial),
            condition(pointer.clone()).pointer_observations(&spatial)
        );
    }

    assert_ne!(
        condition(copied.clone().borrowed()).pointer_observations(&spatial),
        condition(pointer.clone()).pointer_observations(&spatial)
    );

    assert_ne!(
        condition(owned.clone().borrowed()).pointer_observations(&spatial),
        condition(pointer.clone()).pointer_observations(&spatial)
    );

    let replaced =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(3))));

    assert_eq!(
        condition(owned.with_current_contents(replaced.clone())).pointer_observations(&spatial),
        condition(replaced).pointer_observations(&spatial)
    );

    assert_ne!(copied.clone().borrowed().owner_identity(), pointer.borrowed().owner_identity());
    assert!(copied.ownership_identity().is_none());
}

#[test]
fn disjoint_ranges_observe_both_descriptors_and_borrowed_extents() {
    let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("NonOverlapping");
    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let callable = crate::test_support::callable_instance(definition.into());

    let values = (0..4)
        .map(|ordinal| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
                ordinal,
            ))))
        })
        .collect::<Vec<_>>();

    let observed = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            ExecutionCondition::scalar_observation(
                ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
                    4 + index as u32,
                )))),
                value.clone(),
            )
            .borrowed()
        })
        .collect::<Vec<_>>();

    let condition = |arguments| ExecutionCondition::predicate(predicate.into(), callable.substitution(), arguments);
    let spatial = BTreeMap::from([(predicate.into(), &[0, 2][..])]);

    // Borrowing a copied scalar observes its separate storage identity.
    assert_ne!(
        condition(observed).pointer_observations(&spatial),
        condition(values.clone()).pointer_observations(&spatial)
    );

    assert_eq!(
        condition(values.iter().cloned().map(ExecutionCondition::borrowed).collect()).pointer_observations(&spatial),
        condition(values.clone()).pointer_observations(&spatial)
    );

    let mut materialized = values.clone();

    materialized[1] = ExecutionCondition::owned_value(values[3].clone(), values[1].clone());

    assert_eq!(
        condition(materialized).pointer_observations(&spatial),
        condition(values.clone()).pointer_observations(&spatial)
    );

    let mut changed = values.clone();

    changed.swap(0, 2);

    assert_ne!(
        condition(changed).pointer_observations(&spatial),
        condition(values).pointer_observations(&spatial)
    );
}

#[test]
fn contents_replacement_preserves_descriptor_role_without_old_data() {
    let owner =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let previous = ExecutionCondition::boolean(true);
    let next = ExecutionCondition::boolean(false);

    for source in [
        ExecutionCondition::owned_value(owner.clone(), previous.clone()),
        owner.clone().borrowed().with_referent(previous.clone()),
        ExecutionCondition::scalar_observation(owner, previous),
    ] {
        let changed = source.with_current_contents(next.clone());

        assert_eq!(source.ownership_identity(), changed.ownership_identity());
        assert_eq!(changed.computed_value(), &next);
    }
}

#[test]
fn const_calls_observe_current_values_without_loan_identity() {
    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let callable = crate::test_support::callable_instance(definition.into());
    let place = ExecutionPlace::slot(0);
    let input = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
    let call = |value| ExecutionCondition::call(callable, None, [], vec![value], None);
    let loan = input.clone().borrowed();
    let join = crate::ExecutionJoinSite::Block(bray_bound_tree::BoundUnitId::new(0), 1);
    let contents = ExecutionCondition::new(crate::ExecutionConditionKind::Joined(join, place));
    let current = loan.with_referent(contents.clone());

    assert_eq!(call(loan.clone()), call(input));
    assert_eq!(call(current.clone()), call(contents));
    assert_ne!(call(current.clone()), call(loan.clone()));
    assert_eq!(current.owner_identity(), loan.owner_identity());
    assert_eq!(current.owned_components().count(), 0);
}

#[test]
fn borrowed_scalar_contents_retain_storage_authority_and_const_value_semantics() {
    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));

    let callable = crate::test_support::callable_instance(definition.into());

    let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");

    let condition = |value| ExecutionCondition::predicate(symbol.into(), callable.substitution(), vec![value]);

    let call = |value| ExecutionCondition::call(callable, None, [], vec![value], None);

    let stored = |ordinal, value| {
        ExecutionCondition::scalar_observation(
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
                ordinal,
            )))),
            value,
        )
        .borrowed()
    };

    for value in [
        ExecutionCondition::boolean(true),
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0)))),
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(2)))),
    ] {
        let loan = stored(0, value.clone());
        let unchanged = loan.with_referent(value.clone());
        let changed = loan.with_referent(ExecutionCondition::boolean(false));
        let forwarded = loan.with_referent(changed.clone().into_referent());

        assert_eq!(forwarded, changed);

        let unrelated = stored(1, value);

        assert_eq!(condition(unchanged), condition(loan.clone()));

        assert_eq!(
            condition(changed.clone()),
            condition(stored(0, ExecutionCondition::boolean(false)))
        );

        assert_ne!(condition(loan.clone()), condition(unrelated.clone()));
        assert_eq!(call(loan.clone()), call(unrelated));
        assert_ne!(call(loan.clone()), call(changed.clone()));
        assert_eq!(changed.owner_identity(), loan.owner_identity());
        assert_eq!(changed.owned_components().count(), 0);
    }
}

#[test]
fn aggregate_contents_refresh_does_not_introduce_a_scalar_storage_context() {
    let owner =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let current =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    let changed =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(2))));

    let aggregate = ExecutionCondition::owned_value(owner, current);

    assert_eq!(aggregate.storage_contents(), None);

    let inline =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(3))));

    let backing =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(4))));

    let allocated = ExecutionCondition::constructed(
        inline.clone(),
        [(bray_bound_tree::StorageProjection::OwnedTarget, backing.clone())].into(),
    );

    let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));

    assert_eq!(
        allocated.clone().project(bray_bound_tree::StorageProjection::OwnedTarget),
        backing
    );

    assert_eq!(allocated.clone().project(field), inline.clone().project(field));

    let borrowed = allocated.clone().borrowed();
    let stored = ExecutionCondition::owned_value(inline, allocated);

    let outer = ExecutionCondition::reference_value(
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(6))))
            .borrowed(),
        borrowed.clone(),
    );

    let read = ExecutionCondition::storage_value(bray_symbols::CapturedValueOperation::Read, vec![outer].into());

    assert_eq!(
        read.copied_value(),
        &borrowed,
        "one read retains a reference-valued payload instead of following its pointee"
    );

    let observed = ExecutionCondition::scalar_observation(
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(6)))),
        ExecutionCondition::boolean(true),
    );

    let loan = changed.clone().borrowed().with_referent(observed.clone());
    let read = ExecutionCondition::storage_value(bray_symbols::CapturedValueOperation::Read, vec![loan].into());

    assert_eq!(
        read, observed,
        "a read preserves the reached context independently of the loan handle"
    );

    assert!(read.ownership_identity().is_none());

    assert_eq!(
        borrowed.with_referent(stored),
        borrowed,
        "refreshing unchanged reached contents must not invent a contents transition"
    );

    let definition = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
    let callable = crate::test_support::callable_instance(definition.into());
    let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");
    let observe = |value| ExecutionCondition::predicate(predicate.into(), callable.substitution(), vec![value]);

    let alias =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(5))))
            .borrowed()
            .with_referent(aggregate.clone());

    assert_eq!(observe(alias), observe(aggregate.clone().borrowed()));

    let loan = aggregate.borrowed();
    let refreshed = loan.with_referent(changed.clone());

    assert_eq!(refreshed.owner_identity(), loan.owner_identity());
    assert_eq!(refreshed.storage_contents(), None);
    assert_ne!(observe(refreshed), observe(changed.borrowed()));
}

#[test]
fn data_aliases_preserve_identity_without_assuming_numeric_equality() {
    let input = |id| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            id,
        ))))
    };

    let alias = ExecutionCondition::value_alias(input(0), input(1));

    let numeric =
        ExecutionCondition::floating_equality(bray_bound_tree::BoundOperator::Equal, vec![input(0), input(1)]);

    let mut ordinary = BTreeSet::new();

    numeric.clone().assume(true, &mut ordinary);

    assert_ne!(alias.prove_trusted(&BTreeSet::new(), &ordinary), Some(true));

    assert_eq!(
        ExecutionCondition::value_alias(input(0), input(0)),
        ExecutionCondition::boolean(true)
    );

    assert_eq!(ExecutionCondition::value_alias(input(1), input(0)), alias);
    assert!(alias.ownership_identity().is_none());

    for condition in [alias.clone(), numeric] {
        let selected = input(2);

        let guarded = ExecutionCondition::operation(
            bray_bound_tree::BoundOperator::LogicalOr,
            vec![
                ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![selected.clone()]),
                condition.clone(),
            ],
        );

        ordinary.clear();
        guarded.assume(true, &mut ordinary);

        let equalities = |facts: &BTreeSet<_>| {
            super::ExecutionProofCache::default().equalities(&facts.iter().cloned().collect(), None)
        };

        assert!(equalities(&ordinary).is_empty());
        selected.assume(true, &mut ordinary);

        let bindings = equalities(&ordinary);

        assert_eq!(
            input(0).with_equalities(&bindings) == input(1).with_equalities(&bindings),
            condition == alias
        );

        assert_eq!(
            alias.prove_trusted(&BTreeSet::new(), &ordinary),
            (condition == alias).then_some(true)
        );
    }
}

#[test]
fn structural_rewrites_preserve_initialized_nullable_contents() {
    let input = |id| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            id,
        ))))
    };

    let nullable = bray_bound_tree::StorageProjection::NullableValue;
    let source = input(0).present();

    let captured =
        crate::execution_guarantees::owned_snapshot(&source, input(1), &mut { ExecutionCondition::WORK_LIMIT });

    let moved = crate::execution_guarantees::owned_snapshot(&source, input(2), &mut { ExecutionCondition::WORK_LIMIT });

    let values = [(input(1), input(2))].into();

    assert_eq!(captured.with_snapshots(&Default::default()), captured);
    assert_eq!(captured.with_joined_values(&Default::default(), &Default::default()), captured);
    assert_eq!(captured.with_joined_values(&values, &values), moved);

    let mapped = crate::map_execution_condition_references(
        &captured,
        &|value| Ok::<_, std::convert::Infallible>(value),
        &|name| Ok(ExecutionCondition::new(crate::ExecutionConditionKind::Input(name.clone()))),
        &|literal| Ok(Arc::clone(literal)),
        &mut |_, _, _, _, _| unreachable!("the snapshot fixture contains no callable"),
    )
    .expect("identity remapping is infallible");

    assert_eq!(mapped, captured);

    assert!(
        captured
            .owned_components()
            .any(|value| matches!(value.kind(), crate::ExecutionConditionKind::Present(_)))
    );

    assert_eq!(captured.project(nullable), input(1).project(nullable));

    let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");
    let substitution = crate::test_support::empty_substitution(predicate.into());
    let held = |value| ExecutionCondition::predicate(predicate.into(), substitution, vec![value]);

    let republished =
        ExecutionCondition::new(crate::ExecutionConditionKind::Present(Arc::new(input(1).project(nullable))));

    assert_eq!(
        held(republished.clone()),
        held(input(1)),
        "payload extraction retains the whole nullable predicate argument"
    );

    let values = crate::test_support::semantic_values();

    let argument = values
        .intern_constant_term(bray_symbols::ConstantTermData::CallableArgument(SymbolOrdinal::new(1)))
        .expect("the formal argument belongs to the test store");

    let payload = values
        .intern_constant_term(bray_symbols::ConstantTermData::Projection(
            bray_symbols::ConstantProjection::new(argument, bray_symbols::ConstantProjectionKind::NullableValue),
        ))
        .expect("the payload belongs to the test store");

    let term = values
        .intern_constant_term(bray_symbols::ConstantTermData::NullablePresent(payload))
        .expect("the present term belongs to the test store");

    assert_eq!(
        crate::execution_condition_from_type_term(values, term, 2).expect("the portable snapshot is valid"),
        republished
    );
}

#[test]
fn tagged_snapshot_reanchors_only_known_owned_payloads() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let variant = bray_symbols::UnionVariantSymbolId::from_symbol_id(bray_symbols::SymbolId::new(910));

    let field = |ordinal| bray_bound_tree::StorageProjection::ActiveUnionPayloadField {
        variant,
        field: bray_symbols::UnionPayloadFieldSymbolId::from_symbol_id(bray_symbols::SymbolId::new(ordinal)),
    };

    let loan = input(2).borrowed();

    let tag = ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(
        variant,
        Arc::new(ExecutionCondition::unknown()),
    ));

    let source = ExecutionCondition::constructed(
        tag,
        [
            (field(911), input(1)),
            (field(912), loan.clone()),
            (field(913), ExecutionCondition::unknown()),
        ]
        .into(),
    );

    let snapshot = |identity| {
        crate::execution_guarantees::owned_snapshot(&source, identity, &mut { ExecutionCondition::WORK_LIMIT })
    };

    let moved = snapshot(input(0));

    assert_eq!(moved.known_variant(), Some(variant));

    assert_eq!(
        moved.clone().project(field(911)).owner_identity(),
        input(0).project(field(911)).owner_identity()
    );

    assert_eq!(moved.clone().project(field(912)), loan);
    assert_eq!(moved.clone().project(field(913)), ExecutionCondition::unknown());
    assert_eq!(moved.clone().project(field(914)), ExecutionCondition::unknown());

    let unknown = snapshot(ExecutionCondition::unknown());

    assert_eq!(unknown.clone().project(field(911)), ExecutionCondition::unknown());
    assert_eq!(unknown.project(field(912)), loan);
}

#[test]
fn republishing_a_nullable_payload_keeps_one_parent_snapshot() {
    let identity =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let payload =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    let field = bray_bound_tree::StorageProjection::NullableValue;
    let snapshot = ExecutionCondition::constructed(identity, [(field, payload.clone())].into());

    let extraction = snapshot.clone().project(field);

    assert_eq!(extraction.owner_identity(), payload.owner_identity());
    assert_eq!(extraction.clone().present(), snapshot);
    assert_eq!(snapshot.with_component(&[field], extraction), snapshot);

    let scalar = ExecutionCondition::scalar_observation(payload, snapshot.clone());
    let observed = scalar.with_component(&[field], scalar.clone().project(field));

    assert_eq!(observed.with_component(&[field], observed.clone().project(field)), observed);

    let inline = |value: ExecutionCondition| {
        ExecutionCondition::storage_value(
            bray_symbols::CapturedValueOperation::Inline,
            vec![value.project(field)].into(),
        )
    };

    let retained = snapshot.with_component(&[field], inline(snapshot.clone()));

    assert_eq!(retained.with_component(&[field], inline(retained.clone())), retained);
}

#[test]
fn republishing_a_captured_nullable_payload_keeps_its_reference() {
    use bray_bound_tree::{
        StorageAddressValue, StorageCapturedTransition, StorageCapturedValue, StorageIdentity, StoragePath,
        StoragePlanBuilder, StorageProjection, StorageTarget, StorageValueBinding,
    };

    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let payload = input(1).borrowed();
    let field = StorageProjection::NullableValue;
    let enclosing = ExecutionCondition::constructed(input(0), [(field, payload.clone())].into());

    let (unit, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 3);

    let mut plan = StoragePlanBuilder::new(unit.unit(), unit.key().kind());

    let mut target = |index: usize| {
        let id = plan
            .push_identity(StorageIdentity::Temporary(expressions[index]))
            .expect("fixture target has storage");

        StorageTarget::storage(StoragePath::root(id))
    };

    let coordinate = target(0);
    let reached = target(1);
    let mut binding = StorageValueBinding::default();

    binding.address = Some(StorageAddressValue::one(reached.clone()));

    let capture = StorageCapturedValue::new(
        coordinate.clone(),
        StorageCapturedTransition {
            values: [(coordinate, binding)].into(),
            ..StorageCapturedTransition::default()
        },
    );

    let selected = enclosing.clone().project(field).captured_value(capture);
    let published = enclosing.with_component(&[field], selected);
    let projected = published.clone().project(field);

    let stored = projected
        .nullable_payload_snapshot()
        .expect("the projection selects the stored payload");

    assert_eq!(stored.owner_identity(), payload.owner_identity());

    assert_eq!(
        stored.captured_storage().and_then(StorageCapturedValue::known_address),
        Some(&reached)
    );

    assert_eq!(published.with_component(&[field], projected.clone()), published);

    let destination = ExecutionCondition::constructed(input(2), [(field, input(3))].into())
        .captured_value(StorageCapturedValue::new(target(2), StorageCapturedTransition::default()));

    let copied = destination.with_component(&[field], projected);

    let capture = copied
        .captured_storage()
        .expect("destination retains its independent capture")
        .project(field);

    assert_eq!(capture.known_address(), Some(&reached));

    assert_eq!(
        copied.project(field).into_component_data().owner_identity(),
        payload.owner_identity()
    );
}

#[test]
fn nullable_extraction_keeps_the_payload_owner_across_snapshots() {
    let identity =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let payload = identity.clone().project(StorageProjection::NullableValue);

    let snapshot = ExecutionCondition::constructed(
        identity.clone(),
        [(bray_bound_tree::StorageProjection::NullableValue, payload.clone())].into(),
    );

    let extraction = ExecutionCondition::new(crate::ExecutionConditionKind::Projection(
        StorageProjection::NullableValue,
        Arc::new(snapshot.clone()),
    ));

    assert_eq!(snapshot.owner_identity(), &identity);
    assert_eq!(extraction.owner_identity(), payload.owner_identity());
    assert_eq!(extraction.owned_components().collect::<Vec<_>>(), [&payload]);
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
fn observation_paths_distinguish_contents_from_containing_identity() {
    for root in [
        ExecutionCondition::result(),
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0)))),
    ] {
        let left = root.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

        let right = root.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(1)));

        let child = left.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

        let right_child = right.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

        let mut changed = super::ObservationSet::default();

        changed.insert(left.clone());
        assert!(changed.overlaps(&root));
        assert!(changed.overlaps(&left));
        assert!(changed.overlaps(&child));
        assert!(!changed.overlaps(&right));
        assert!(!changed.contains(&right_child));
        assert!(!changed.contains(&root));
        assert!(changed.contains(&child));
        assert!(!right.clone().borrowed().observes(&left));
        assert!(root.clone().borrowed().observes(&left));
        assert!(left.clone().borrowed().observes(&root));

        changed.insert(right);

        assert!(changed.contains(&right_child));

        assert!(
            !ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
                condition: Arc::new(left),
                captured: true
            })
            .observes(&root)
        );
    }
}

#[test]
fn data_reached_through_a_loan_is_borrowed_through_that_loan() {
    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let loan = input(0).borrowed();

    let reached = ExecutionCondition::new(crate::ExecutionConditionKind::Observation {
        owner: Arc::new(loan.clone()),
        contents: Arc::new(input(1)),
        kind: super::ExecutionObservationKind::Scalar,
    });

    let borrowed = reached.borrowed();

    assert_eq!(borrowed.owner_identity(), &loan);

    // A canonical reference stays unchanged when a join renames unrelated values.
    let unrelated = BTreeMap::from([(input(99), ExecutionCondition::boolean(false))]);

    assert_eq!(borrowed.with_joined_values(&unrelated, &unrelated), borrowed);
}

#[test]
fn retained_borrow_paths_do_not_retain_the_referents_ownership() {
    let owner =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let field = owner.clone().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

    let mut retained = super::ObservationSet::default();

    retained.insert(owner.clone().borrowed());
    assert!(retained.contains(&owner.clone().borrowed()));
    assert!(retained.contains(&field.clone().borrowed()));
    assert!(!retained.contains(&owner));
    assert!(!retained.contains(&field));
    assert!(!retained.overlaps(&owner));
    assert!(!retained.overlaps(&field));

    let live = super::RetainedSnapshots::from_iter([owner.clone().borrowed()]);

    assert!(live.retains_witness_carrier(&field, |referent| referent == &field));
    assert!(!live.retains_owner(&field));

    let unrelated =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    assert!(!live.retains_witness_carrier(&unrelated, |_| true));

    let descriptor = unrelated.clone();

    let reached = super::RetainedSnapshots::from_iter([ExecutionCondition::reference_value(
        descriptor.clone(),
        field.clone(),
    )]);

    assert!(reached.retains_witness_carrier(&descriptor, |referent| referent == &field));
    assert!(!reached.retains_witness_carrier(&descriptor, |referent| referent == &unrelated));
    assert!(!reached.retains_owner(&descriptor));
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
fn repeated_component_observation_keeps_the_original_snapshot() {
    let original =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let nested = StorageProjection::TupleElement(SymbolOrdinal::new(1));

    for first in [
        StorageProjection::TupleElement(SymbolOrdinal::new(0)),
        StorageProjection::NullableValue,
    ] {
        let path = [first, nested];
        let value = original.clone().project(first).project(nested);

        assert_eq!(original.with_component(&path, value), original);

        let changed = original.with_component(&path, ExecutionCondition::boolean(true));

        assert_ne!(changed, original);

        assert_eq!(
            changed.clone().project(first).project(nested),
            ExecutionCondition::boolean(true)
        );

        let updated = changed.with_component(&path, ExecutionCondition::boolean(false));
        let expected = original.with_component(&path, ExecutionCondition::boolean(false));

        assert_eq!(updated, expected);

        if first == StorageProjection::NullableValue {
            let payload = changed.project(first);

            let updated = payload.with_component(&[nested], ExecutionCondition::boolean(false));

            assert_eq!(updated.present(), expected);
        }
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

#[test]
fn owned_renaming_reaches_compact_input_fields_without_equating_borrows() {
    let root =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let first = StorageProjection::TupleElement(SymbolOrdinal::new(0));
    let second = StorageProjection::TupleElement(SymbolOrdinal::new(1));
    let replacement = ExecutionCondition::result().project(first);
    let specific = ExecutionCondition::result().project(second);

    let replacements = [
        (root.clone(), replacement.clone()),
        (root.clone().project(first), specific.clone()),
    ]
    .into();

    for (subject, expected) in [
        (root.clone().project(second).borrowed(), replacement.project(second).borrowed()),
        (
            root.project(first).project(second).borrowed(),
            specific.project(second).borrowed(),
        ),
    ] {
        assert_eq!(subject.with_joined_values(&replacements, &replacements), expected);

        assert_eq!(subject.with_equalities(&replacements), subject);

        let entry = ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
            condition: Arc::new(subject),
            captured: true,
        });

        assert_eq!(entry.with_joined_values(&replacements, &replacements), entry);
    }
}

#[test]
fn predecessor_snapshots_do_not_expand_their_surviving_owner_recursively() {
    let owner =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let first = StorageProjection::TupleElement(SymbolOrdinal::new(0));
    let second = StorageProjection::TupleElement(SymbolOrdinal::new(1));
    let unchanged = owner.clone().project(second);

    let snapshot = ExecutionCondition::constructed(
        owner.clone(),
        [
            (
                bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(0)),
                ExecutionCondition::boolean(true),
            ),
            (
                bray_bound_tree::StorageProjection::TupleElement(SymbolOrdinal::new(1)),
                unchanged.clone(),
            ),
        ]
        .into(),
    );

    let snapshots = [(owner.clone(), snapshot.clone())].into();

    assert_eq!(owner.clone().with_snapshots(&snapshots), snapshot);

    assert_eq!(
        owner.project(first).with_snapshots(&snapshots),
        ExecutionCondition::boolean(true)
    );

    assert_eq!(unchanged.with_snapshots(&snapshots), unchanged);
}

#[test]
fn carrier_implication_preserves_trusted_provenance_through_negated_guards() {
    use bray_bound_tree::BoundOperator;

    let tag = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let present =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

    let ordinary =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(2))));

    let trusted = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ordinary.clone())));
    let not = |value| ExecutionCondition::operation(BoundOperator::LogicalNot, vec![value]);

    let or = |left, right| ExecutionCondition::operation(BoundOperator::LogicalOr, vec![left, right]);

    let active = ExecutionCondition::operation(BoundOperator::LogicalAnd, vec![tag.clone(), present.clone()]);

    let published = or(not(active), trusted.clone());
    let declared = or(not(tag), or(not(present), trusted.clone()));

    assert!(published.implies(&declared));
    assert!(declared.implies(&published));
    assert!(trusted.implies(&ordinary));
    assert!(!ordinary.implies(&trusted));

    let empty = BTreeSet::new();
    let evidence = BTreeSet::from([(published.clone(), true)]);
    let proof = super::ExecutionProof::new(&evidence, &empty);

    for _ in 0..2 {
        assert_eq!(proof.decide(&declared), Some(true));
        assert_eq!(proof.decide(&published), Some(true));
        assert_eq!(proof.decide(&trusted), None, "unknown guard cannot release its evidence");
        assert_eq!(proof.decide(&ExecutionCondition::unknown()), None);
    }

    let ordinary_only = BTreeSet::from([(ordinary.clone(), true)]);
    let replaced = super::ExecutionProof::new(&empty, &ordinary_only);

    assert_eq!(replaced.decide(&trusted), None, "another context cannot retain prior authority");
    assert_eq!(replaced.decide(&declared), None);

    let unresolved = or(ordinary, ExecutionCondition::unknown());

    assert!(!unresolved.implies(&unresolved));
}

#[test]
fn boolean_publication_forgets_local_atoms_under_both_polarities() {
    use bray_bound_tree::BoundOperator::{LogicalAnd, LogicalNot, LogicalOr};

    let input = |ordinal| {
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
            ordinal,
        ))))
    };

    let left = input(0);
    let right = input(1);

    let local = ExecutionCondition::new(crate::ExecutionConditionKind::InitializedSnapshot(
        ExecutionPlace::slot(2),
        Arc::new(ExecutionCondition::boolean(true)),
        Arc::new(input(2)),
    ));

    let not = |condition| ExecutionCondition::operation(LogicalNot, vec![condition]);
    let and = |left, right| ExecutionCondition::operation(LogicalAnd, vec![left, right]);
    let or = |left, right| ExecutionCondition::operation(LogicalOr, vec![left, right]);
    let relation = or(and(left.clone(), local.clone()), and(right.clone(), not(local.clone())));

    let retain = |condition: &ExecutionCondition| {
        matches!(condition.kind(), crate::ExecutionConditionKind::Input(_)).then(|| condition.clone())
    };

    for (condition, holds, expected) in [
        (relation.clone(), true, or(left.clone(), right.clone())),
        (relation.clone(), false, ExecutionCondition::boolean(true)),
        (not(relation.clone()), true, ExecutionCondition::boolean(true)),
        (not(relation), false, or(left.clone(), right.clone())),
        (or(left.clone(), local.clone()), true, ExecutionCondition::boolean(true)),
        (and(left.clone(), local.clone()), false, ExecutionCondition::boolean(true)),
        (local.clone(), true, ExecutionCondition::boolean(true)),
        (not(local.clone()), true, ExecutionCondition::boolean(true)),
    ] {
        let projected = condition.boolean_consequence(holds, &mut { retain });

        assert_eq!(projected, expected);

        let premise = if holds {
            condition
        } else {
            not(condition)
        };

        assert!(premise.implies(&projected), "{premise:?} must imply {projected:?}");

        assert_eq!(
            projected.prove_trusted(&BTreeSet::new(), &BTreeSet::from([(premise, true)])),
            Some(true)
        );
    }
}

#[test]
fn boolean_publication_visits_a_repeated_part_once() {
    use bray_bound_tree::BoundOperator::{LogicalAnd, LogicalOr};

    let atom =
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

    let local = ExecutionCondition::new(crate::ExecutionConditionKind::InitializedSnapshot(
        ExecutionPlace::slot(1),
        Arc::new(ExecutionCondition::boolean(true)),
        Arc::new(atom.clone()),
    ));

    let mut relation = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
        LogicalAnd,
        vec![atom.clone(), local].into(),
    ));

    for index in 0..10 {
        relation = ExecutionCondition::new(crate::ExecutionConditionKind::Operation(
            if index % 2 == 0 {
                LogicalOr
            } else {
                LogicalAnd
            },
            vec![relation.clone(), relation].into(),
        ));
    }

    let projected = relation.boolean_consequence(true, &mut |condition| {
        matches!(condition.kind(), crate::ExecutionConditionKind::Input(_)).then(|| condition.clone())
    });

    assert_eq!(
        projected, atom,
        "forgetting the local conjunct retains the portable consequence"
    );
}

#[test]
fn mutated_fields_share_their_owner_epoch_without_equating_other_fields_or_epochs() {
    let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 2);

    let owners = [
        ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0)))),
        ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0])),
    ];

    let first = StorageProjection::TupleElement(SymbolOrdinal::new(0));
    let second = StorageProjection::TupleElement(SymbolOrdinal::new(1));
    let mutation = bray_bound_tree::StorageMutation::Operation(expressions[0].into());
    let later = bray_bound_tree::StorageMutation::Operation(expressions[1].into());

    for owner in owners {
        let field = owner.clone().project(first);
        let changed = ExecutionCondition::post_state(mutation, field.clone());

        assert_eq!(changed, ExecutionCondition::post_state(mutation, owner.clone()).project(first));
        assert_eq!(changed, ExecutionCondition::post_state(mutation, changed.clone()));

        assert_eq!(
            changed.clone().project(second),
            ExecutionCondition::post_state(mutation, field.clone().project(second))
        );

        assert_ne!(changed, field);
        assert_ne!(changed, ExecutionCondition::post_state(later, owner.clone()).project(first));
        assert_ne!(changed, ExecutionCondition::post_state(mutation, owner.clone()).project(second));

        assert_ne!(
            ExecutionCondition::post_state(mutation, owner.clone().borrowed()).project(first),
            ExecutionCondition::post_state(mutation, owner.project(first).borrowed())
        );
    }
}

#[test]
fn produced_unknown_scalar_components_take_the_producer_identity() {
    let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 1);

    let parameter = bray_symbols::CallableParameterSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));

    let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(
        &ExecutionPlace::from(bray_bound_tree::BoundReferenceTarget::Surface(parameter.into())),
    )));

    let mutation = bray_bound_tree::StorageMutation::Operation(expressions[0].into());
    let producer = ExecutionCondition::post_state(mutation, owner);

    let unknown = StorageProjection::ProductField(bray_symbols::StructFieldSymbolId::from_symbol_id(
        bray_symbols::SymbolId::new(901),
    ));

    let known = StorageProjection::ProductField(bray_symbols::StructFieldSymbolId::from_symbol_id(
        bray_symbols::SymbolId::new(902),
    ));

    let data = ExecutionCondition::boolean(true);

    // A callee summary describes a replaced aggregate whose component data is not portable.
    let written = ExecutionCondition::constructed(
        ExecutionCondition::unknown(),
        [
            (
                unknown,
                ExecutionCondition::scalar_observation(ExecutionCondition::unknown(), ExecutionCondition::unknown()),
            ),
            (known, ExecutionCondition::scalar_observation(data.clone(), data.clone())),
        ]
        .into_iter()
        .collect(),
    )
    .with_producer(producer.clone());

    assert_eq!(
        written.clone().project(unknown).copied_value(),
        &producer.clone().project(unknown),
        "fresh data needs an identity that the callee postcondition can describe"
    );

    assert_eq!(written.project(known).copied_value(), &data);
}
