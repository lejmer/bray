use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::BoundOperator;

use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use crate::{ExecutionCondition, ExecutionPlace};

use super::super::current::ValueAvailability;
use super::super::state::ExecutionState;

/// The joined current places and results that a join snapshots in both predecessors.
pub(super) struct JoinedValues<'value, R> {
    pub(super) current: &'value BTreeMap<ExecutionPlace, ExecutionCondition>,
    /// Each joined result with the predecessor values it joins.
    pub(super) results: R,
    /// The place roots to snapshot, or every root when absent.
    pub(super) collected: Option<&'value BTreeSet<crate::PlaceRoot>>,
}

/// The snapshots of each predecessor that instantiate the joined current places and results during
/// proof. Guards that select the active parts of each joined owner are added to `guards`.
pub(super) fn join_snapshots<'value, R>(
    states: [&ExecutionState; 2],
    joined_values: JoinedValues<'value, R>,
    guards: &mut BTreeSet<(ExecutionCondition, ExecutionCondition)>,
) -> [BTreeMap<ExecutionCondition, ExecutionCondition>; 2]
where
    R: IntoIterator<Item = ([Option<&'value ExecutionCondition>; 2], &'value ExecutionCondition)>,
{
    let JoinedValues { current, results, collected } = joined_values;
    let mut inputs = [BTreeMap::new(), BTreeMap::new()];
    let absent = states.map(absent_observations);

    let mut join = JoinSnapshots {
        inputs: &mut inputs,
        guards,
        absent: [&absent[0], &absent[1]],
    };

    for (place, joined) in current {
        if collected.is_some_and(|roots| !roots.contains(&place.root)) {
            continue;
        }

        let source = states.map(|state| {
            (super::merge::resolved_availability(state, place) != ValueAvailability::Absent)
                .then(|| place.value_in(&state.current).unwrap_or_else(ExecutionCondition::unknown))
        });

        collect_observations(
            &mut join,
            [source[0].as_ref(), source[1].as_ref()],
            joined,
            &ExecutionCondition::boolean(true),
            Some(place),
            &mut { ExecutionCondition::WORK_LIMIT },
        );
    }

    for (source, joined) in results {
        collect_observations(&mut join, source, joined, &ExecutionCondition::boolean(true), None, &mut {
            ExecutionCondition::WORK_LIMIT
        });
    }

    inputs
}

/// The snapshots and guards that one join collects, with each predecessor's known absences.
struct JoinSnapshots<'join> {
    inputs: &'join mut [BTreeMap<ExecutionCondition, ExecutionCondition>; 2],
    guards: &'join mut BTreeSet<(ExecutionCondition, ExecutionCondition)>,
    absent: [&'join BTreeMap<ExecutionCondition, std::sync::Arc<bray_symbols::ConstantValueData>>; 2],
}

fn absent_observations(
    state: &ExecutionState,
) -> BTreeMap<ExecutionCondition, std::sync::Arc<bray_symbols::ConstantValueData>> {
    state
        .ordinary_proof()
        .ordinary_facts()
        .filter_map(|(condition, holds)| condition.nullable_absence(*holds))
        .map(|(subject, absent)| (subject.clone(), std::sync::Arc::clone(absent)))
        .collect()
}

fn collect_observations(
    join: &mut JoinSnapshots<'_>,
    sources: [Option<&ExecutionCondition>; 2],
    joined: &ExecutionCondition,
    active: &ExecutionCondition,
    origin: Option<&ExecutionPlace>,
    budget: &mut usize,
) {
    if sources.iter().all(Option::is_none) {
        return;
    }

    let Some(remaining) = budget.checked_sub(1) else {
        return;
    };

    *budget = remaining;

    if joined == &ExecutionCondition::unknown() {
        return;
    }

    if let crate::ExecutionConditionKind::Present(_) = joined.value_inside_capture().kind() {
        for (source, inputs) in sources.into_iter().zip(join.inputs.iter_mut()) {
            if let Some(source) = source {
                insert_snapshot(inputs, joined, source, origin);
            }
        }

        let payload = joined.clone().project(bray_bound_tree::StorageProjection::NullableValue);
        let sources = project_sources(sources, joined, &payload, bray_bound_tree::StorageProjection::NullableValue);

        collect_observations(
            join,
            [sources[0].as_ref(), sources[1].as_ref()],
            &payload,
            active,
            origin,
            budget,
        );

        return;
    }

    let Some((role, owner)) = joined.ownership_identity() else {
        if joined.observation_kind() == Some(ObservationKind::Scalar) {
            collect_reached_data(sources, joined, join.inputs, origin, budget);
        }

        return;
    };

    let owner = owner.clone();
    let observed = std::cell::OnceCell::new();

    for (source, inputs) in sources.into_iter().zip(join.inputs.iter_mut()) {
        let Some(source) = source else {
            continue;
        };

        // A retained phi owner can still have different predecessor contents.
        // Proof inserts that existing snapshot once, without rewriting identity.
        if !matches!(
            owner.kind(),
            crate::ExecutionConditionKind::Unknown
                | crate::ExecutionConditionKind::Boolean(_)
                | crate::ExecutionConditionKind::Literal(_)
        ) {
            insert_snapshot(inputs, &owner, source, origin);
        }

        // Proof needs the complete predecessor value as well as its identity.
        // Rebuilding an opaque value from projected fields changes its snapshot.
        if role != ObservationKind::Reference {
            insert_snapshot(inputs, joined, source, origin);

            if source
                .ownership_identity()
                .is_some_and(|(role, _)| role == ObservationKind::Owned)
            {
                let observed = observed.get_or_init(|| joined.clone().borrowed().predicate_observation());

                if !observed.contains_unknown() {
                    // An unchanged predecessor value observes the same predicate argument.
                    let previous = if source == joined {
                        observed.clone()
                    } else {
                        source.clone().borrowed().predicate_observation()
                    };

                    insert_snapshot(inputs, observed, &previous, origin);
                }
            }
        }
    }

    if role == ObservationKind::Reference {
        collect_reached_data(sources, joined, join.inputs, origin, budget);
        return;
    }

    if let crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Owned, .. } =
        joined.value_inside_capture().kind()
        && !matches!(
            contents.kind(),
            crate::ExecutionConditionKind::Unknown
                | crate::ExecutionConditionKind::Literal(_)
                | crate::ExecutionConditionKind::Boolean(_)
        )
    {
        // Current contents need no independent owner. Keep this actual carrier
        // while matching its data against the corresponding predecessor data.
        for (source, inputs) in sources.into_iter().zip(join.inputs.iter_mut()) {
            if let Some(source) = source {
                insert_reached_snapshot(inputs, contents, source.computed_value(), false, origin);
            }
        }
    }

    // Payload authority is conditional on every enclosing active case. A test
    // of an inner tag alone has no meaning on an inactive outer payload.
    let presence = sources
        .into_iter()
        .zip(join.absent)
        .find_map(|(source, absent)| {
            let source = source?;

            source
                .known_absence()
                .or_else(|| absent.get(source))
                .or_else(|| absent.get(source.owner_identity()))
        })
        .map(|absent| {
            ExecutionCondition::operation(
                BoundOperator::LogicalAnd,
                vec![
                    active.clone(),
                    ExecutionCondition::operation(
                        BoundOperator::NotEqual,
                        vec![
                            joined.clone(),
                            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::clone(
                                absent,
                            ))),
                        ],
                    ),
                ],
            )
        });

    if let Some(presence) = &presence {
        insert_guard(join.guards, &owner, presence.clone());
    }

    let mut fields = BTreeSet::new();

    for source in sources.into_iter().flatten().map(ExecutionCondition::computed_value) {
        if let Some(variant) = source.known_variant() {
            insert_guard(
                join.guards,
                &owner,
                ExecutionCondition::operation(
                    BoundOperator::LogicalAnd,
                    vec![active.clone(), joined.clone().matches_variant(variant)],
                ),
            );
        }

        match source.kind() {
            crate::ExecutionConditionKind::Constructed(_, components) => {
                fields.extend(components.iter().map(|(field, _)| *field));
            }
            crate::ExecutionConditionKind::Present(_) => {
                fields.insert(bray_bound_tree::StorageProjection::NullableValue);
            }
            _ => {}
        }
    }

    for field in fields {
        let active = match field {
            bray_bound_tree::StorageProjection::ActiveUnionPayloadField { variant, .. } => {
                ExecutionCondition::operation(
                    BoundOperator::LogicalAnd,
                    vec![active.clone(), joined.clone().matches_variant(variant)],
                )
            }
            bray_bound_tree::StorageProjection::NullableValue => presence.clone().unwrap_or_else(|| active.clone()),
            _ => active.clone(),
        };

        if matches!(field, bray_bound_tree::StorageProjection::ActiveUnionPayloadField { .. }) {
            insert_guard(join.guards, &owner, active.clone());
        }

        let selected = joined.clone().project(field);
        let values = project_sources(sources, joined, &selected, field);

        if let [Some(left), Some(right)] = values.each_ref().map(Option::as_ref)
            && let (crate::ExecutionConditionKind::Boolean(left), crate::ExecutionConditionKind::Boolean(right)) =
                (left.computed_value().kind(), right.computed_value().kind())
            && left != right
            && !selected.computed_value().contains_unknown()
        {
            let predicate = selected.computed_value().clone();

            let guard =
                ExecutionCondition::operation(BoundOperator::LogicalAnd, vec![active.clone(), predicate.clone()]);

            insert_guard(join.guards, &owner, guard);

            if !matches!(active.kind(), crate::ExecutionConditionKind::Boolean(true)) {
                let opposite = ExecutionCondition::operation(BoundOperator::LogicalNot, vec![predicate]);

                insert_guard(
                    join.guards,
                    &owner,
                    ExecutionCondition::operation(BoundOperator::LogicalAnd, vec![active.clone(), opposite]),
                );
            }
        }

        collect_observations(
            join,
            [values[0].as_ref(), values[1].as_ref()],
            &selected,
            &active,
            origin,
            budget,
        );
    }
}

/// Projects each predecessor value, reusing the joined projection for an
/// unchanged value and one projection for a value both predecessors share.
fn project_sources(
    sources: [Option<&ExecutionCondition>; 2],
    joined: &ExecutionCondition,
    selected: &ExecutionCondition,
    field: bray_bound_tree::StorageProjection,
) -> [Option<ExecutionCondition>; 2] {
    let project = |source: &ExecutionCondition| {
        if source == joined {
            selected.clone()
        } else {
            source.clone().project(field)
        }
    };

    match sources {
        [Some(left), Some(right)] if left == right => {
            let value = project(left);

            [Some(value.clone()), Some(value)]
        }
        _ => sources.map(|source| source.map(project)),
    }
}

fn collect_reached_data(
    sources: [Option<&ExecutionCondition>; 2],
    joined: &ExecutionCondition,
    inputs: &mut [BTreeMap<ExecutionCondition, ExecutionCondition>; 2],
    origin: Option<&ExecutionPlace>,
    budget: &mut usize,
) {
    if sources.iter().all(Option::is_none) {
        return;
    }

    let Some(remaining) = budget.checked_sub(1) else {
        return;
    };

    *budget = remaining;

    let joined = joined.computed_value();
    let sources = sources.map(|source| source.map(ExecutionCondition::computed_value));

    if matches!(
        joined.kind(),
        crate::ExecutionConditionKind::Unknown
            | crate::ExecutionConditionKind::Literal(_)
            | crate::ExecutionConditionKind::Boolean(_)
    ) {
        return;
    }

    // These substitutions instantiate an actual predecessor's reached data
    // during proof. They do not create an ownership mapping or another origin.
    for (source, inputs) in sources.into_iter().zip(inputs.iter_mut()) {
        let Some(source) = source else {
            continue;
        };

        insert_reached_snapshot(inputs, joined, source, true, origin);
    }

    if let crate::ExecutionConditionKind::Constructed(_, fields) = joined.kind() {
        for (field, value) in fields.iter() {
            let sources = sources.map(|source| source.map(|source| source.clone().project(*field)));

            collect_reached_data([sources[0].as_ref(), sources[1].as_ref()], value, inputs, origin, budget);
        }
    }
}

fn insert_reached_snapshot(
    inputs: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    joined: &ExecutionCondition,
    source: &ExecutionCondition,
    include_owner_base: bool,
    origin: Option<&ExecutionPlace>,
) {
    insert_snapshot(inputs, joined, source, origin);

    // An unlisted component projects through the constructed value's base.
    // A joined base is a data identity, so only the actual predecessor snapshot
    // can answer that projection. This map grants no ownership on its own.
    if let crate::ExecutionConditionKind::Constructed(base, _) = joined.kind()
        && (include_owner_base && base.ownership_identity().is_some()
            || matches!(base.kind(), crate::ExecutionConditionKind::Joined(..)))
    {
        insert_snapshot(inputs, base, source, origin);
    }
}

fn insert_snapshot(
    inputs: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    joined: &ExecutionCondition,
    source: &ExecutionCondition,
    origin: Option<&ExecutionPlace>,
) {
    // A stored join is read from its own place. Aliases can retain older captures
    // of that place and cannot replace its predecessor snapshot.
    if let Some(origin) = origin
        && let Some((root, _)) = joined.observation_path()
        && let crate::ExecutionConditionKind::Joined(_, place) = root.kind()
        && !origin.contains(place)
        && !place.contains(origin)
    {
        return;
    }

    // The name of a changed value still stands for what the value held before the change.
    if source.owner_identity() == joined && !describes(source, joined) {
        return;
    }

    // Predicates already observe the logical value. Physical capture coordinates
    // belong to storage transport and cannot make two proof operands disagree.
    let source = if source == joined {
        None
    } else {
        Some(source.without_captured_storage())
    };

    let joined = joined.without_captured_storage();
    let source = source.unwrap_or_else(|| joined.clone());

    inputs
        .entry(joined.clone())
        .and_modify(|previous| {
            if *previous == source {
                return;
            }

            // An identity pin contributes no competing contents for the same owner.
            if *previous == joined && source.has_same_owner(&joined) {
                *previous = source.clone();
            } else if source != joined || !previous.has_same_owner(&joined) {
                *previous = ExecutionCondition::unknown();
            }
        })
        .or_insert(source);
}

/// Whether a value is the one with this name, possibly with more known about it. Otherwise, it changed and kept its owner.
fn describes(value: &ExecutionCondition, name: &ExecutionCondition) -> bool {
    use crate::ExecutionConditionKind as Kind;

    let component = |field, value: &ExecutionCondition| describes(value, &name.clone().project(field));

    match value.kind() {
        _ if value == name => true,
        Kind::CapturedValue { value, .. } | Kind::DeferredValue { value, .. } | Kind::Tagged(_, value) => {
            describes(value, name)
        }
        Kind::Present(payload) => component(bray_bound_tree::StorageProjection::NullableValue, payload),
        Kind::Constructed(base, fields) => {
            describes(base, name) && fields.iter().all(|(field, value)| component(*field, value))
        }
        Kind::Observation { owner, contents, .. } => {
            owner.as_ref() == name
                && !contents
                    .observation_path()
                    .is_some_and(|(root, _)| matches!(root.kind(), Kind::PostState(..) | Kind::Joined(..)))
        }
        _ => false,
    }
}

fn insert_guard(
    guards: &mut BTreeSet<(ExecutionCondition, ExecutionCondition)>,
    owner: &ExecutionCondition,
    guard: ExecutionCondition,
) {
    if !matches!(
        guard.kind(),
        crate::ExecutionConditionKind::Boolean(_) | crate::ExecutionConditionKind::Unknown
    ) {
        guards.insert((owner.clone(), guard.clone()));

        guards.insert((
            owner.clone(),
            ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard]),
        ));
    }
}
