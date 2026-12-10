use std::collections::BTreeMap;

use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use crate::execution_guarantees::{ExecutionCondition, ExecutionSubstitution, SnapshotSubstitution};

use super::super::super::current::ValueAvailability;
use super::super::super::state::ExecutionState;

use super::current::resolved_availability;

/// Only independently live objects can prevent rebasing a moved result. Retired
/// storage keeps terminal data, but that snapshot is no longer another owner.
pub(in crate::analysis::guarantee::flow) fn stable_observations(
    left: &ExecutionState,
    right: &ExecutionState,
) -> (
    std::collections::BTreeSet<ExecutionCondition>,
    std::collections::BTreeSet<ExecutionCondition>,
) {
    let mut values = std::collections::BTreeSet::new();
    let mut identities = std::collections::BTreeSet::new();

    let absent = |place: &crate::ExecutionPlace| {
        resolved_availability(left, place) == ValueAvailability::Absent
            || resolved_availability(right, place) == ValueAvailability::Absent
    };

    for (shared, root_place, root) in left.current.live_roots(&right.current) {
        if shared {
            // Both predecessors hold this root version, so each live entry equals itself.
            for form in left.current.stable_forms(root_place, root) {
                if absent(&form.place) {
                    continue;
                }

                if let Some((_, owner)) = form.value.ownership_identity() {
                    identities.insert(owner.clone());
                }

                values.insert(form.predicate.clone());
                values.insert(form.borrowed.clone());
                values.insert(form.value.clone());
            }

            continue;
        }

        for (place, value) in left.current.root_live_entries(root_place, root) {
            let Some(other) = right.current.live_entry(place) else {
                continue;
            };

            if absent(place) {
                continue;
            }

            if let Some((role, owner)) = value.ownership_identity()
                && other.ownership_identity() == Some((role, owner))
            {
                identities.insert(owner.clone());
            }

            if value == other {
                let borrowed = value.clone().borrowed();

                values.insert(borrowed.predicate_observation());
                values.insert(borrowed);
                values.insert(value.clone());
            }
        }
    }

    (values, identities)
}

pub(super) fn current_replacements(
    state: &ExecutionState,
    joined_values: &BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
    stable_values: &std::collections::BTreeSet<ExecutionCondition>,
    stable_identities: &std::collections::BTreeSet<ExecutionCondition>,
    map: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    identities: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
) {
    for (place, joined) in joined_values {
        // Terminal snapshots remain readable for postconditions. They cannot
        // rename data retained by live storage through another alias.
        if resolved_availability(state, place) == ValueAvailability::Absent {
            continue;
        }

        let value = place.value_in(&state.current).unwrap_or_else(ExecutionCondition::unknown);

        result_replacements(&value, joined, stable_values, stable_identities, map, identities);
    }
}

pub(super) fn common_join_conditions(
    (left, left_renames): (&ExecutionState, &ExecutionSubstitution<'_>),
    (right, right_renames): (&ExecutionState, &ExecutionSubstitution<'_>),
    joined: &BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
) -> Vec<(ExecutionCondition, bool)> {
    let mut left_inputs = BTreeMap::new();
    let mut right_inputs = BTreeMap::new();
    let mut left_candidates = BTreeMap::<_, Vec<ExecutionCondition>>::new();
    let mut right_candidates = BTreeMap::<_, Vec<ExecutionCondition>>::new();

    for (place, value) in joined {
        let value = joined_proof_value(value);

        if value == &ExecutionCondition::unknown() {
            continue;
        }

        for (state, inputs, candidates) in [
            (left, &mut left_inputs, &mut left_candidates),
            (right, &mut right_inputs, &mut right_candidates),
        ] {
            // A terminal snapshot does not hold the joined value. Its stale data
            // would rename unrelated occurrences of that value, such as a literal.
            if resolved_availability(state, place) == ValueAvailability::Absent {
                continue;
            }

            let reached = place.value_in(&state.current).unwrap_or_else(ExecutionCondition::unknown);

            let input = joined_proof_value(&reached);

            if input != value {
                insert_replacement(inputs, value, input);
            }

            if !matches!(
                (input).kind(),
                crate::ExecutionConditionKind::Literal(_)
                    | crate::ExecutionConditionKind::Boolean(_)
                    | crate::ExecutionConditionKind::Unknown
            ) {
                let joined = candidates.entry(input.clone()).or_default();

                if !joined.contains(value) {
                    joined.push(value.clone());
                }
            }
        }
    }

    // These are proposals, not renamings of established facts. A copied input may
    // still exist elsewhere, and a literal may occur in unrelated slots. Prove each
    // proposal against both predecessors before exposing it on the joined value.
    let no_owners = BTreeMap::new();
    let mut candidates = std::collections::BTreeSet::new();

    for (state, proposals) in [(left, left_candidates), (right, right_candidates)] {
        // Several joined values can have received one value. Its facts apply to each of them.
        let alternatives = proposals.values().map(Vec::len).max().unwrap_or(1);

        let names = (0..alternatives)
            .map(|alternative| {
                proposals
                    .iter()
                    .map(|(input, joined)| (input.clone(), joined.get(alternative).unwrap_or(&joined[0]).clone()))
                    .collect::<BTreeMap<_, _>>()
            })
            .collect::<Vec<_>>();

        let substitutions = names
            .iter()
            .map(|names| ExecutionSubstitution::new(names, &no_owners))
            .collect::<Vec<_>>();

        for (condition, holds) in &state.assumptions {
            // A disjunction between values records which branches this predecessor took.
            if matches!(
                condition.kind(),
                crate::ExecutionConditionKind::Operation(bray_bound_tree::BoundOperator::LogicalOr, _)
            ) && !condition.observes_one_value()
            {
                continue;
            }

            let mut first = None;

            for substitution in &substitutions {
                let proposed = substitution.value(condition);

                // No value in this fact has another joined name.
                if first.as_ref() == Some(&proposed) {
                    break;
                }

                first.get_or_insert_with(|| proposed.clone());

                let proposal = (proposed, *holds);

                // The join keeps a fact that both predecessors hold and no rename changes.
                let kept = [(left, left_renames), (right, right_renames)]
                    .into_iter()
                    .all(|(state, renames)| {
                        state.assumptions.contains(&proposal) && renames.value(&proposal.0) == proposal.0
                    });

                if !kept {
                    candidates.insert(proposal);
                }
            }
        }
    }

    let snapshots = [left_inputs, right_inputs];

    let [left_inputs, right_inputs] = snapshots.each_ref().map(SnapshotSubstitution::new);

    candidates
        .into_iter()
        .filter(|(condition, holds)| {
            [(left, &left_inputs), (right, &right_inputs)]
                .into_iter()
                .all(|(state, inputs)| {
                    let instantiated = inputs.apply(condition);

                    let proven = instantiated.prove_ordinary(&state.assumptions, Some(&state.proofs));

                    proven == Some(*holds)
                })
        })
        .collect()
}

pub(super) fn joined_proof_value(value: &ExecutionCondition) -> &ExecutionCondition {
    if value.observation_kind() == Some(ObservationKind::Scalar) {
        value.computed_value()
    } else {
        value
    }
}

pub(in crate::analysis::guarantee::flow) fn result_replacements(
    value: &ExecutionCondition,
    joined: &ExecutionCondition,
    stable_values: &std::collections::BTreeSet<ExecutionCondition>,
    stable_identities: &std::collections::BTreeSet<ExecutionCondition>,
    values: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    identities: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
) {
    // A retained component is a complete unchanged observation. Shield it from
    // broader substitutions of the container's changed contents.
    if value == joined {
        values.insert(value.clone(), value.clone());

        if let Some((_, owner)) = value.ownership_identity() {
            identities.insert(owner.clone(), owner.clone());
        }

        return;
    }

    if value == joined.owner_identity()
        && !matches!(
            joined.kind(),
            crate::ExecutionConditionKind::Observation {
                kind: ObservationKind::Owned | ObservationKind::Reference,
                ..
            }
        )
        || joined == &ExecutionCondition::unknown()
        || matches!(
            (value).kind(),
            crate::ExecutionConditionKind::Literal(_)
                | crate::ExecutionConditionKind::Boolean(_)
                | crate::ExecutionConditionKind::Unknown
        )
    {
        return;
    }

    if value
        .ownership_identity()
        .is_some_and(|(_, owner)| owner.observation_path().is_some())
        && joined
            .ownership_identity()
            .is_some_and(|(_, owner)| owner.observation_path().is_some())
    {
        borrowed_replacements(value, joined, stable_values, values);
    }

    // An extracted nullable payload keeps the snapshot that its owner constructed.
    fn snapshot(value: &ExecutionCondition) -> &ExecutionCondition {
        value.nullable_payload_snapshot().unwrap_or(value).value_inside_capture()
    }

    let contents = snapshot(value);

    if let crate::ExecutionConditionKind::Present(payload) = contents.kind() {
        if !stable_values.contains(value) {
            insert_replacement(values, value, joined);
        }

        let joined_contents = snapshot(joined);

        if contents != value && !stable_values.contains(contents) {
            insert_replacement(values, contents, joined_contents);
        }

        if !stable_values.contains(contents) && contents != joined_contents {
            // A reference to the entire present wrapper can share its payload's
            // owner. Rename the exact reference without renaming the owner twice.
            borrowed_replacements(contents, joined_contents, stable_values, values);
        }

        // The present wrapper of a nullable's own payload is that nullable, so its owner moves to the
        // joined nullable. Other presence wraps the payload's existing owner. Move that owner to the
        // selected payload, never to both the nullable root and its child.
        match payload.nullable_payload_owner() {
            Some(nullable) => {
                result_replacements(&nullable, joined_contents, stable_values, stable_identities, values, identities)
            }
            None => result_replacements(
                payload,
                &joined_contents
                    .clone()
                    .project(bray_bound_tree::StorageProjection::NullableValue),
                stable_values,
                stable_identities,
                values,
                identities,
            ),
        }

        return;
    }

    if let Some((ObservationKind::Reference, owner)) = value.ownership_identity() {
        if let Some((ObservationKind::Reference, joined_owner)) = joined.ownership_identity() {
            if !stable_values.contains(value) {
                insert_replacement(values, value, joined);
            }

            if owner != joined_owner && !stable_identities.contains(owner) {
                insert_replacement(identities, owner, joined_owner);
            }

            reached_data_replacements(value, joined, stable_values, values, &mut { ExecutionCondition::WORK_LIMIT });
        }

        return;
    }

    if !stable_values.contains(value) {
        insert_replacement(values, value, joined);
    }

    if value.observation_kind() == Some(ObservationKind::Scalar)
        && joined.observation_kind() == Some(ObservationKind::Scalar)
    {
        reached_data_replacements(value, joined, stable_values, values, &mut { ExecutionCondition::WORK_LIMIT });

        return;
    }

    // A complete owned snapshot also names its tag through the base observation.
    // Move that observation with its payload, preserving any independently live alias.
    // Presence wraps its payload's existing owner, which moves with the payload below.
    if let (Some((role, owner)), Some((joined_role, joined_owner))) =
        (value.ownership_identity(), joined.ownership_identity())
        && role == joined_role
        && !wraps_payload_owner(value, owner)
    {
        if owner != value
            && owner != joined_owner
            && !stable_values.contains(owner)
            && !stable_identities.contains(owner)
        {
            let contents = match value.value_inside_capture().kind() {
                crate::ExecutionConditionKind::Observation { contents, .. } => contents,
                _ => value.value_inside_capture(),
            };

            keep_replaced_components(owner, contents, values, &mut { ExecutionCondition::WORK_LIMIT });

            // An owner whose whole contents were replaced keeps its name too.
            if values.get(owner) != Some(owner) {
                insert_replacement(values, owner, joined_owner);
            }
        }

        if owner != joined_owner && !stable_identities.contains(owner) {
            insert_replacement(identities, owner, joined_owner);
        }
    }

    match value.kind() {
        crate::ExecutionConditionKind::Observation {
            contents,
            kind: ObservationKind::Owned | ObservationKind::Reference,
            ..
        } => {
            let source = value.current_referent().unwrap_or(contents);

            // The joined value can keep a capture that this predecessor lacks.
            // Its contents still pair with the source contents, never with the
            // whole observation, whose owner names the storage and not a value.
            let joined = joined
                .current_referent()
                .unwrap_or_else(|| match joined.value_inside_capture().kind() {
                    crate::ExecutionConditionKind::Observation {
                        contents,
                        kind: ObservationKind::Owned | ObservationKind::Reference,
                        ..
                    } => contents.as_ref(),
                    _ => joined,
                });

            result_replacements(source, joined, stable_values, stable_identities, values, identities);
        }
        _ => {
            let mut projections = value.component_projections();

            projections.extend(joined.component_projections());

            for field in projections {
                result_replacements(
                    &value.clone().project(field),
                    &joined.clone().project(field),
                    stable_values,
                    stable_identities,
                    values,
                    identities,
                );
            }
        }
    }
}

/// Renaming an owner also renames every fact about its components. A component that the predecessor has since
/// replaced keeps its name, because facts about the earlier contents say nothing about the joined value.
fn keep_replaced_components(
    owner: &ExecutionCondition,
    contents: &ExecutionCondition,
    values: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    budget: &mut usize,
) {
    // A nullable payload view names the payload that its owner holds, and a capture only records where it lives.
    let contents = contents.clone().into_component_data();

    // An observation of the component that still holds the component's own contents has not replaced it.
    let held = match contents.value_inside_capture().kind() {
        crate::ExecutionConditionKind::Observation { contents, .. } => contents.as_ref(),
        _ => contents.value_inside_capture(),
    };

    if owner == held {
        return;
    }

    let projections = contents.component_projections();

    // Past the budget, the whole remaining component keeps its name.
    let Some(remaining) = budget.checked_sub(1).filter(|_| !projections.is_empty()) else {
        values.entry(owner.clone()).or_insert_with(|| owner.clone());

        return;
    };

    *budget = remaining;

    for field in projections {
        keep_replaced_components(&owner.clone().project(field), &contents.clone().project(field), values, budget);
    }
}

fn borrowed_replacements(
    source: &ExecutionCondition,
    joined: &ExecutionCondition,
    stable: &std::collections::BTreeSet<ExecutionCondition>,
    values: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
) {
    let source = source.clone().borrowed();
    let joined = joined.clone().borrowed();
    let observation = source.predicate_observation();

    // Predicates observe the same snapshot without its physical capture. The
    // value rewrite still carries the full snapshot for storage consumers. A
    // source without a capture is that predicate observation, so it names the
    // joined predicate observation however the joined side was reached.
    if observation == source {
        if !stable.contains(&source) {
            insert_replacement(values, &source, &joined.predicate_observation());
        }

        return;
    }

    if !observation.contains_unknown() && !stable.contains(&observation) {
        insert_replacement(values, &observation, &joined.predicate_observation());
    }

    if !stable.contains(&source) {
        insert_replacement(values, &source, &joined);
    }
}

fn reached_data_replacements(
    source: &ExecutionCondition,
    joined: &ExecutionCondition,
    stable_values: &std::collections::BTreeSet<ExecutionCondition>,
    values: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    budget: &mut usize,
) {
    let Some(remaining) = budget.checked_sub(1) else {
        return;
    };

    *budget = remaining;

    // A parent loan and a separately observed component can contribute the
    // same datum. A scalar result contributes its observed contents.
    let source = source.computed_value();
    let joined = joined.computed_value();

    if source == joined {
        // An unchanged datum shields itself from replacements of its changed
        // container, including implicit fields exposed by the joined snapshot.
        values.insert(source.clone(), source.clone());
        return;
    }

    if !stable_values.contains(source)
        && !matches!(
            source.kind(),
            crate::ExecutionConditionKind::Unknown
                | crate::ExecutionConditionKind::Literal(_)
                | crate::ExecutionConditionKind::Boolean(_)
        )
    {
        // Rebase actual reached data, without replacing any carrier identity.
        insert_replacement(values, source, joined);
    }

    let mut projections = source.component_projections();

    projections.extend(joined.component_projections());

    for field in projections {
        reached_data_replacements(
            &source.clone().project(field),
            &joined.clone().project(field),
            stable_values,
            values,
            budget,
        );
    }
}

/// A loop header reuses its joined names in every iteration. A predecessor that now holds another value
/// can still have facts about the earlier value with that name, which must not apply to the new one.
pub(super) fn forget_replaced_values(
    state: &ExecutionState,
    joined_values: &BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
    values: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
) {
    for (place, joined) in joined_values {
        if let Some(value) = place.value_in(&state.current)
            && resolved_availability(state, place) != ValueAvailability::Absent
        {
            forget_replaced_data(&value, joined, values);
        }
    }
}

fn forget_replaced_data(
    source: &ExecutionCondition,
    joined: &ExecutionCondition,
    values: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
) {
    let source = source.computed_value();
    let joined = joined.computed_value();

    if source == joined {
        return;
    }

    let mut projections = source.component_projections();

    projections.extend(joined.component_projections());

    if projections.is_empty() {
        if joined.roots() != 0 {
            values.entry(joined.clone()).or_insert_with(ExecutionCondition::unknown);
        }

        return;
    }

    for field in projections {
        forget_replaced_data(&source.clone().project(field), &joined.clone().project(field), values);
    }
}

/// Whether this nullable's payload has the nullable's own owner, so the nullable only wraps it.
fn wraps_payload_owner(value: &ExecutionCondition, owner: &ExecutionCondition) -> bool {
    let crate::ExecutionConditionKind::Observation { contents, .. } = value.value_inside_capture().kind() else {
        return false;
    };

    let crate::ExecutionConditionKind::Constructed(_, fields) = contents.value_inside_capture().kind() else {
        return false;
    };

    fields.iter().any(|(field, payload)| {
        *field == bray_bound_tree::StorageProjection::NullableValue
            && payload.ownership_identity().is_some_and(|(_, payload)| payload == owner)
    })
}

fn insert_replacement(
    replacements: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    value: &ExecutionCondition,
    joined: &ExecutionCondition,
) {
    // A value shared by differently merged aliases has no unique replacement.
    replacements
        .entry(value.clone())
        .and_modify(|prior| {
            if prior != joined {
                *prior = ExecutionCondition::unknown();
            }
        })
        .or_insert_with(|| joined.clone());
}

#[cfg(test)]
mod tests {
    use super::{BTreeMap, ExecutionCondition, ExecutionState, current_replacements};

    #[test]
    fn joined_ordinary_facts_read_each_predecessor_snapshot_once() {
        use crate::ExecutionConditionKind::Input;
        use crate::ExecutionPlace;

        let place = |ordinal| ExecutionPlace::slot(ordinal);

        let [joined, left_value, left_other, right_value, right_other] =
            [2, 3, 4, 5, 6].map(|ordinal| ExecutionCondition::new(Input(crate::ValueName::initial(&place(ordinal)))));

        let predecessor = |first: &ExecutionCondition, second: &ExecutionCondition, holds| {
            let mut state = ExecutionState::default();

            state.assign(place(0), first.clone());
            state.assign(place(1), second.clone());
            first.clone().assume(holds, &mut state.assumptions);
            second.clone().assume(false, &mut state.assumptions);

            state
        };

        let left = predecessor(&left_value, &left_other, true);
        let right = predecessor(&right_value, &right_other, true);

        let published = BTreeMap::from([(place(0), joined.clone()), (place(1), left_value.clone())]);

        let empty = BTreeMap::new();
        let unchanged = super::ExecutionSubstitution::new(&empty, &empty);
        let facts = super::common_join_conditions((&left, &unchanged), (&right, &unchanged), &published);

        assert!(facts.contains(&(joined.clone(), true)));
        assert!(facts.contains(&(left_value, false)));

        let alternate = predecessor(&right_value, &right_other, false);
        let facts = super::common_join_conditions((&left, &unchanged), (&alternate, &unchanged), &published);

        assert!(!facts.contains(&(joined, true)));
    }

    #[test]
    fn terminal_snapshots_do_not_rename_joined_conditions() {
        use crate::ExecutionConditionKind::{Input, Literal, Operation};
        use crate::ExecutionPlace;
        use bray_bound_tree::BoundOperator;
        use bray_symbols::{ConstantValueData, ConstantValueKind, IntegerConstant};

        let place = |ordinal| ExecutionPlace::slot(ordinal);

        let integer = |value| {
            ExecutionCondition::new(Literal(std::sync::Arc::new(ConstantValueData::new(
                crate::test_support::error_type(),
                ConstantValueKind::Integer(IntegerConstant::from_u64(value)),
            ))))
        };

        let counter = ExecutionCondition::new(Input(crate::ValueName::initial(&place(1))));

        let equals = |value| {
            ExecutionCondition::new(Operation(BoundOperator::Equal, vec![counter.clone(), integer(value)].into()))
        };

        let first = equals(0);

        // Each predecessor retains a retired argument snapshot whose value differs
        // from the other predecessor. Only the counter distinguishes the paths.
        let predecessor = |retired, facts: &[(u64, bool)]| {
            let mut state = ExecutionState::default();

            let retired = super::super::super::super::current::CurrentValue {
                value: integer(retired),
                availability: super::ValueAvailability::Absent,
            };

            state.current.replace(place(0), retired);

            for (value, holds) in facts {
                equals(*value).assume(*holds, &mut state.assumptions);
            }

            state
        };

        let left = predecessor(2, &[(0, true), (2, false)]);
        let right = predecessor(0, &[(0, false), (2, true)]);
        let published = BTreeMap::from([(place(0), integer(0))]);

        let empty = BTreeMap::new();
        let unchanged = super::ExecutionSubstitution::new(&empty, &empty);
        let facts = super::common_join_conditions((&left, &unchanged), (&right, &unchanged), &published);

        assert!(!facts.contains(&(first.clone(), false)), "{facts:?}");
        assert!(!facts.contains(&(first, true)), "{facts:?}");
    }

    #[test]
    fn unchanged_scalar_observations_do_not_follow_an_overwritten_copy() {
        let input = |id| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(id)));
        let field = |id| bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(id));
        let scalar = ExecutionCondition::scalar_observation(input(1), input(2));

        let source =
            ExecutionCondition::constructed(input(0), [(field(0), scalar.clone()), (field(1), input(2))].into());

        let joined =
            ExecutionCondition::constructed(input(0), [(field(0), scalar.clone()), (field(1), input(3))].into());

        let mut values = BTreeMap::new();
        let mut identities = BTreeMap::new();

        super::result_replacements(
            &source,
            &joined,
            &Default::default(),
            &Default::default(),
            &mut values,
            &mut identities,
        );

        assert_eq!(
            scalar.with_joined_values(&values, &identities),
            scalar,
            "an unchanged scalar context retains its original immutable copied value"
        );

        assert_eq!(
            input(2).with_joined_values(&values, &identities),
            input(3),
            "the overwritten observation still moves to its new contents"
        );
    }

    #[test]
    fn a_captured_joined_owner_keeps_the_returned_value_apart_from_its_storage() {
        let (unit, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 1);

        let mut plan = bray_bound_tree::StoragePlanBuilder::new(unit.unit(), unit.key().kind());

        let slot = plan
            .push_identity(bray_bound_tree::StorageIdentity::Temporary(expressions[0]))
            .expect("the captured call result has a storage slot");

        let capture = bray_bound_tree::StorageCapturedValue::new(
            bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slot)),
            Default::default(),
        );

        let input = |id| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(id)));
        let field = |id| bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(id));

        // A call returns a moved argument. Its storage is still the caller's input.
        let returned =
            ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0])).project(field(0));

        let contents = |value| ExecutionCondition::constructed(returned.clone(), [(field(0), value)].into());
        let owned = |value| ExecutionCondition::observation(input(0), contents(value), super::ObservationKind::Owned);

        let mut values = BTreeMap::new();
        let mut identities = BTreeMap::new();

        super::result_replacements(
            &owned(input(1)),
            &owned(input(2)).captured_value(capture),
            &Default::default(),
            &Default::default(),
            &mut values,
            &mut identities,
        );

        assert_eq!(
            returned.with_joined_values(&values, &identities),
            returned,
            "the returned value does not become the initial value of the storage it moved back into"
        );

        assert_eq!(
            input(1).with_joined_values(&values, &identities),
            input(2),
            "the returned contents still move to the joined contents"
        );
    }

    #[test]
    fn a_renamed_owner_keeps_the_names_of_replaced_components() {
        let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 2);

        let input = |id| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(id)));
        let field = |id| bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(id));

        let snapshot =
            |index: usize| ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[index]));

        // The predecessor's storage is an earlier snapshot whose first field it has since replaced.
        let (earlier, joined) = (snapshot(0), snapshot(1));

        let owned = |owner: &ExecutionCondition, value| {
            ExecutionCondition::observation(
                owner.clone(),
                ExecutionCondition::constructed(owner.clone(), [(field(0), value)].into()),
                super::ObservationKind::Owned,
            )
        };

        let mut values = BTreeMap::new();
        let mut identities = BTreeMap::new();

        super::result_replacements(
            &owned(&earlier, input(1)),
            &owned(&joined, input(2)),
            &Default::default(),
            &Default::default(),
            &mut values,
            &mut identities,
        );

        assert_eq!(
            earlier.clone().project(field(0)).with_joined_values(&values, &identities),
            earlier.clone().project(field(0)),
            "the replaced field of the earlier snapshot is not the joined field"
        );

        assert_eq!(
            earlier.clone().project(field(1)).with_joined_values(&values, &identities),
            joined.clone().project(field(1)),
            "an unchanged field still moves with its owner"
        );

        assert_eq!(input(1).with_joined_values(&values, &identities), input(2));
    }

    #[test]
    fn a_reference_reached_with_and_without_a_capture_names_one_joined_reference() {
        let (unit, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 1);

        let mut plan = bray_bound_tree::StoragePlanBuilder::new(unit.unit(), unit.key().kind());

        let slot = plan
            .push_identity(bray_bound_tree::StorageIdentity::Temporary(expressions[0]))
            .expect("the captured value has a storage slot");

        let capture = bray_bound_tree::StorageCapturedValue::new(
            bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slot)),
            Default::default(),
        );

        let input = |id| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(id)));
        let owned = |owner, contents| ExecutionCondition::observation(owner, contents, super::ObservationKind::Owned);

        let source = owned(input(0), input(1));
        let joined = owned(input(2), input(3)).captured_value(capture.clone());

        let mut values = BTreeMap::new();

        // A nullable payload reaches the same source once inside its capture and once as plain contents.
        super::borrowed_replacements(
            &source.clone().captured_value(capture),
            &joined,
            &Default::default(),
            &mut values,
        );

        super::borrowed_replacements(&source, &joined, &Default::default(), &mut values);

        assert_eq!(
            values.get(&source.borrowed()),
            Some(&joined.borrowed().predicate_observation()),
            "both routes name the same joined reference"
        );
    }

    #[test]
    fn an_extracted_present_payload_moves_its_owner_only_to_the_joined_payload() {
        use bray_bound_tree::StorageProjection::NullableValue;

        let input = |id| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(id)));
        let owned = |owner, contents| ExecutionCondition::observation(owner, contents, super::ObservationKind::Owned);

        // A nested nullable result holds a present input in its payload. Each payload's owner still holds its own
        // contents, so the join renames it.
        let payload = owned(input(0), input(0));
        let value = ExecutionCondition::constructed(input(2), [(NullableValue, payload.clone().present())].into());

        let joined = ExecutionCondition::constructed(
            input(3),
            [(
                NullableValue,
                ExecutionCondition::constructed(input(4), [(NullableValue, owned(input(5), input(5)))].into()),
            )]
            .into(),
        );

        let mut values = BTreeMap::new();
        let mut identities = BTreeMap::new();

        super::result_replacements(
            &value.project(NullableValue),
            &joined.clone().project(NullableValue),
            &Default::default(),
            &Default::default(),
            &mut values,
            &mut identities,
        );

        assert_eq!(
            input(0).with_joined_values(&values, &identities),
            joined.project(NullableValue).project(NullableValue),
            "the payload's owner moves to the joined payload, not to the nullable that contains it"
        );
    }

    #[test]
    fn a_nullable_that_wraps_its_payloads_owner_moves_that_owner_only_to_the_joined_payload() {
        use bray_bound_tree::StorageProjection::NullableValue;

        let input = |id| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(id)));
        let owned = |owner, contents| ExecutionCondition::observation(owner, contents, super::ObservationKind::Owned);

        // An adapted input wraps its owner in a nullable without changing that owner, which still holds its own
        // contents.
        let wrapped = |owner: ExecutionCondition, payload_owner: ExecutionCondition, base| {
            owned(
                owner,
                ExecutionCondition::constructed(
                    base,
                    [(NullableValue, owned(payload_owner.clone(), payload_owner))].into(),
                ),
            )
        };

        let joined = wrapped(input(3), input(4), input(5));

        // The first nullable shares its payload's owner. The second has an owner of its own.
        for container in [input(0), input(6)] {
            let mut values = BTreeMap::new();
            let mut identities = BTreeMap::new();

            super::result_replacements(
                &wrapped(container.clone(), input(0), input(2)),
                &joined,
                &Default::default(),
                &Default::default(),
                &mut values,
                &mut identities,
            );

            assert_eq!(
                input(0).with_joined_values(&values, &identities),
                input(4),
                "the payload's owner moves to the joined payload, not to the nullable that wraps it"
            );

            if container != input(0) {
                assert_eq!(container.with_joined_values(&values, &identities), input(3));
            }
        }
    }

    #[test]
    fn retired_snapshots_cannot_rename_live_loan_data() {
        let place = crate::ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(1)));
        let source = owner.clone().borrowed();
        let field = bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));

        let joined = source.with_referent(ExecutionCondition::constructed(
            owner,
            [(field, ExecutionCondition::boolean(false))].into(),
        ));

        for retired in [false, true] {
            let mut state = ExecutionState::default();

            state.current.insert(place.clone(), source.clone());

            if retired {
                state.current.retire(&place);
            }

            let mut values = BTreeMap::new();
            let mut identities = BTreeMap::new();

            current_replacements(
                &state,
                &[(place.clone(), joined.clone())].into(),
                &Default::default(),
                &Default::default(),
                &mut values,
                &mut identities,
            );

            assert_eq!(
                values.is_empty(),
                retired,
                "only a live observation contributes a value replacement"
            );

            assert!(identities.is_empty(), "loan contents cannot replace their physical identity");

            assert_eq!(
                state.current.get(&place),
                Some(&source),
                "terminal data remains available for contract checking"
            );
        }
    }

    #[test]
    fn reference_data_join_preserves_unchanged_nested_data() {
        let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 1);

        let source = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0]));
        let field = bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));
        let marker = source.clone().project(field).project(field).project(field);

        let data = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(9)))
            .with_component(
                &[bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0)); 3],
                marker.clone(),
            );

        let joined = ExecutionCondition::owned_value(source.clone(), data);
        let mut values = BTreeMap::new();

        super::reached_data_replacements(&source, &joined, &Default::default(), &mut values, &mut {
            ExecutionCondition::WORK_LIMIT
        });

        assert_eq!(
            marker.with_joined_values(&values, &BTreeMap::new()),
            marker,
            "joining changed containers must not erase unchanged nested data"
        );
    }

    #[test]
    fn bare_current_inputs_preserve_only_the_unchanged_nested_observation() {
        use crate::ExecutionPlace;
        use bray_bound_tree::{BoundUnitId, StorageProjection};
        use bray_symbols::SymbolOrdinal;

        let place = ExecutionPlace::slot(0);
        let root = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let nested = StorageProjection::TupleElement(SymbolOrdinal::new(1));
        let child = root.clone().project(field);
        let original = child.clone().project(nested);
        let join = crate::ExecutionJoinSite::Block(BoundUnitId::new(0), 1);
        let version = ExecutionCondition::new(crate::ExecutionConditionKind::Joined(join, place.clone()));

        for unchanged in [true, false] {
            let current = if unchanged {
                original.clone()
            } else {
                version.clone().project(field).project(nested)
            };

            let joined = ExecutionCondition::owned_value(
                root.clone(),
                ExecutionCondition::constructed(
                    version.clone(),
                    [(
                        field,
                        ExecutionCondition::owned_value(
                            child.clone(),
                            ExecutionCondition::constructed(version.clone().project(field), [(nested, current)].into()),
                        ),
                    )]
                    .into(),
                ),
            );

            let mut state = ExecutionState::default();

            state.current.insert(place.clone(), root.clone());

            let mut values = BTreeMap::new();
            let mut identities = BTreeMap::new();

            current_replacements(
                &state,
                &[(place.clone(), joined)].into(),
                &Default::default(),
                &Default::default(),
                &mut values,
                &mut identities,
            );

            assert_eq!(
                original.with_joined_values(&values, &identities) == original,
                unchanged,
                "unchanged={unchanged}"
            );
        }
    }
}
