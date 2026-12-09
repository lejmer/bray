use std::collections::{BTreeMap, BTreeSet};

use bray_base::PersistentMap;

use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use crate::execution_guarantees::{ExecutionCondition, ExecutionJoinSite, common_components};

use super::super::super::current::{CurrentValue, ValueAvailability};
use super::super::super::state::ExecutionState;

use super::join::ExecutionJoin;
use super::replacements::joined_proof_value;

pub(super) fn joined_current_owners(
    target: &ExecutionState,
    incoming: &ExecutionState,
    join: ExecutionJoin,
    joined_values: &BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
) -> super::super::super::ownership::OwnedResults {
    let mut owners = super::super::super::ownership::OwnedResults::default();
    let published = join.published();

    for (place, joined) in joined_values {
        if *joined == ExecutionCondition::unknown() {
            continue;
        }

        let left_available = resolved_availability(target, place);
        let right_available = resolved_availability(incoming, place);

        // Retained terminal data does not publish another ownership layout for
        // a value that may already have moved into a live result.
        if left_available == ValueAvailability::Absent && right_available == ValueAvailability::Absent {
            continue;
        }

        let left = place.value_in(&target.current).unwrap_or_else(ExecutionCondition::unknown);
        let right = place.value_in(&incoming.current).unwrap_or_else(ExecutionCondition::unknown);

        if published != Some(place) && left == right && joined == &left {
            let layout = target.owned_results.get(&left);

            if layout == incoming.owned_results.get(&right) {
                if let Some(layout) = layout {
                    // Rewriting other observations can rekey the predecessor's
                    // ledger. Keep the agreed record for this unchanged value.
                    owners.entry(joined.clone()).or_insert_with(|| layout.clone());
                }

                continue;
            }
        }

        let ownership = if left_available == ValueAvailability::Absent {
            incoming.owned_result(&right)
        } else if right_available == ValueAvailability::Absent {
            target.owned_result(&left)
        } else {
            super::super::witnesses::owned_alternatives((target, &left), (incoming, &right), joined)
        };

        // The name of a published result also names the joined value. Its fresh components are projections of
        // that name, so they read this layout and not one the name had before the join.
        if let Some(identity) = join.published_identity(place) {
            owners.insert(identity, ownership.clone());
        }

        owners.insert(joined.clone(), ownership);
    }

    owners
}

pub(super) fn publish_joined_values(
    target: &mut ExecutionState,
    incoming: &mut ExecutionState,
    joined_values: BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
    mut availability: BTreeMap<crate::ExecutionPlace, ValueAvailability>,
    results: Vec<(bray_bound_tree::BoundExpressionId, ExecutionCondition)>,
) -> bool {
    let mut changed = false;

    for (place, value) in joined_values {
        let slot = CurrentValue {
            value,
            availability: availability.remove(&place).expect("joined place has availability"),
        };

        changed |= target.current.publish_joined_slot(place, slot);
    }

    for (expression, value) in results {
        changed |= target.pending_results.get(&expression) != Some(&value);
        target.pending_results.insert(expression, value.clone());
        incoming.pending_results.insert(expression, value);
    }

    changed
}

pub(in crate::analysis::guarantee::flow) fn resolved_availability(
    state: &ExecutionState,
    place: &crate::ExecutionPlace,
) -> ValueAvailability {
    resolve_availability(state, &state.current.availability(place))
}

pub(in crate::analysis::guarantee::flow) fn resolve_availability(
    state: &ExecutionState,
    availability: &ValueAvailability,
) -> ValueAvailability {
    match availability {
        ValueAvailability::Guarded(guard) => match guard.prove_ordinary(&state.assumptions, Some(&state.proofs)) {
            Some(true) => ValueAvailability::Present,
            Some(false) => ValueAvailability::Absent,
            None => availability.clone(),
        },
        _ => availability.clone(),
    }
}

pub(super) fn assume_availability(
    state: &mut ExecutionState,
    guard: &ExecutionCondition,
    available: ValueAvailability,
) {
    let condition = match available {
        ValueAvailability::Present => (guard.clone(), true),
        ValueAvailability::Absent => (guard.clone(), false),
        ValueAvailability::Guarded(previous) if &previous == guard => return,
        ValueAvailability::Guarded(previous) => (ExecutionCondition::value_alias(guard.clone(), previous), true),
        ValueAvailability::Unknown => return,
    };

    condition.0.assume(condition.1, &mut state.assumptions);
}

pub(in crate::analysis::guarantee::flow) fn joined_observation(
    site: ExecutionJoinSite,
    place: &crate::ExecutionPlace,
) -> ExecutionCondition {
    ExecutionCondition::new(crate::ExecutionConditionKind::Joined(site, place.clone()))
}

/// The joined value and availability of the current places that a join assembles.
pub(super) struct JoinedCurrent {
    pub(super) values: BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
    pub(super) availability: BTreeMap<crate::ExecutionPlace, ValueAvailability>,
    /// Each owner whose joined availability is guarded, with that guard.
    pub(super) availability_guards: BTreeSet<(ExecutionCondition, ExecutionCondition)>,
    /// Each guard of a joined availability, with the availability it replaces in each predecessor.
    pub(super) availability_facts: Vec<(ExecutionCondition, ValueAvailability, ValueAvailability)>,
    /// The roots whose observations the join collects for conditional facts. None selects every root.
    pub(super) collected_places: JoinedRoots,
    /// For each predecessor, the places that it holds no value for. Its storage there is absent, or an owner holds
    /// another variant. What it last recorded there says nothing about the joined value.
    pub(super) unheld: [BTreeSet<crate::ExecutionPlace>; 2],
    /// Whether a joined value or availability differs from one of the predecessors.
    pub(super) changed: bool,
}

/// Join the value and availability of every observed current place of both predecessors.
/// Truth that both predecessors prove about a joined value is added to `facts`.
pub(super) fn join_current(
    target: &ExecutionState,
    incoming: &ExecutionState,
    join: ExecutionJoin,
    facts: &mut Vec<(ExecutionCondition, bool)>,
) -> JoinedCurrent {
    let observed = target
        .current
        .keys()
        .chain(incoming.current.keys())
        .chain(join.published())
        .collect::<BTreeSet<_>>();

    let contents = std::cell::OnceCell::new();
    let mut names = BTreeMap::new();
    let unknown = ExecutionCondition::unknown();

    let slots = predecessor_slots(target, incoming, &observed);

    let (joined_places, collected_places) =
        proportional_places(&slots, join, &target.pending_results, &incoming.pending_results);

    let mut current = JoinedCurrent {
        values: BTreeMap::new(),
        availability: BTreeMap::new(),
        availability_guards: BTreeSet::new(),
        availability_facts: Vec::new(),
        collected_places,
        unheld: Default::default(),
        changed: false,
    };

    for (place, [left_value, right_value], [left_available, right_available]) in slots {
        if !joined_places.as_ref().is_none_or(|places| places.contains(&place.root)) {
            continue;
        }

        let value = left_value.as_ref().unwrap_or(&unknown);
        let other = right_value.as_ref().unwrap_or(&unknown);

        let (slot, held) = join_current_value(
            (target, value, &left_available),
            (incoming, other, &right_available),
            place,
            join,
            || {
                contents.get_or_init(|| {
                    super::super::joins::current_content_identities(
                        target,
                        incoming,
                        &observed,
                        join.observation_site(),
                    )
                })
            },
            facts,
        );

        for (unheld, held) in current.unheld.iter_mut().zip(held) {
            if !held {
                unheld.insert(place.clone());
            }
        }

        let joined = match join.observation_site() {
            // The next iteration reuses the names of a loop header. A copy that keeps its value needs its own name.
            Some(site)
                if !matches!(join, ExecutionJoin::LoopHeader(_))
                    && left_available != ValueAvailability::Absent
                    && right_available != ValueAvailability::Absent =>
            {
                share_joined_contents(slot.value, [value, other], &joined_observation(site, place), &mut names)
            }
            _ => slot.value,
        };

        let available = slot.availability;

        if left_available != right_available
            && let ValueAvailability::Guarded(guard) = &available
        {
            current
                .availability_facts
                .push((guard.clone(), left_available, right_available));

            if let Some((_, owner)) = joined.ownership_identity() {
                current.availability_guards.insert((owner.clone(), guard.clone()));
            }
        }

        current.changed |=
            target.current.availability(place) != available || incoming.current.availability(place) != available;

        current.availability.insert(place.clone(), available);

        join_current_truth((value, target), (other, incoming), &joined, facts);

        current.changed |= left_value.as_ref() != Some(&joined) || right_value.as_ref() != Some(&joined);

        // A place sorts after its ancestors. Complete those snapshots before renaming predicates.
        super::super::super::state::update_parent_observations(&mut current.values, place, &joined);
        current.values.insert(place.clone(), joined);
    }

    current
}

type PredecessorSlot<'a> = (
    &'a crate::ExecutionPlace,
    [Option<ExecutionCondition>; 2],
    [ValueAvailability; 2],
);

/// Each observed place's value and resolved availability in both predecessors.
fn predecessor_slots<'a>(
    target: &ExecutionState,
    incoming: &ExecutionState,
    observed: &BTreeSet<&'a crate::ExecutionPlace>,
) -> Vec<PredecessorSlot<'a>> {
    observed
        .iter()
        .map(|&place| {
            if target.current.shares_root(&incoming.current, place) {
                // A shared root holds the same slot. Only a guarded availability can resolve differently.
                let value = place.value_in(&target.current);
                let availability = target.current.availability(place);

                let available = match availability {
                    ValueAvailability::Guarded(_) => [
                        resolve_availability(target, &availability),
                        resolve_availability(incoming, &availability),
                    ],
                    _ => [availability.clone(), availability],
                };

                return (place, [value.clone(), value], available);
            }

            let values = [
                place.value_in(&target.current),
                place.value_in(&incoming.current),
            ];

            let available = [
                resolved_availability(target, place),
                resolved_availability(incoming, place),
            ];

            (place, values, available)
        })
        .collect()
}

type JoinedRoots = Option<BTreeSet<crate::PlaceRoot>>;

/// The storage roots whose places a join assembles and whose observations it
/// collects for conditional facts. None selects every root.
///
/// A place that holds the same value and availability in both predecessors
/// keeps its slot. Its root still joins when it shares a root with a changed
/// place, or when its value can contain a changed value or result. Only a
/// join site can give a changed place the joined identity of an earlier visit,
/// so a join without a site collects only the changed roots.
fn proportional_places(
    slots: &[PredecessorSlot<'_>],
    join: ExecutionJoin,
    left_results: &PersistentMap<bray_bound_tree::BoundExpressionId, ExecutionCondition>,
    right_results: &PersistentMap<bray_bound_tree::BoundExpressionId, ExecutionCondition>,
) -> (JoinedRoots, JoinedRoots) {
    // A published result replaces its storage with a joined identity.
    if matches!(join, ExecutionJoin::Result { published: Some(_), .. }) {
        return (None, None);
    }

    let unchanged = |values: &[Option<ExecutionCondition>; 2], available: &[ValueAvailability; 2]| {
        values[0] == values[1] && available[0] == available[1]
    };

    // A changed value without identified roots can occur inside any value.
    let rooted = |value: &ExecutionCondition| {
        if value.roots() == 0 {
            u64::MAX
        } else {
            value.roots()
        }
    };

    let mut roots = BTreeSet::new();
    let mut changed = 0;

    for (place, values, available) in slots {
        if !unchanged(values, available) {
            roots.insert(place.root.clone());
            changed |= values.iter().flatten().fold(0, |bits, value| bits | rooted(value));
        }
    }

    for results in [left_results, right_results] {
        changed |= results.values().fold(0, |bits, value| bits | rooted(value));
    }

    let collected = join.observation_site().is_none().then(|| roots.clone());

    for (place, values, available) in slots {
        // A rootless composite can equal a changed component. Unknown and
        // constant values never key a replacement.
        if unchanged(values, available)
            && values[0].as_ref().is_some_and(|value| {
                value.may_contain(changed)
                    || value.roots() == 0
                        && !matches!(
                            value.kind(),
                            crate::ExecutionConditionKind::Unknown
                                | crate::ExecutionConditionKind::Literal(_)
                                | crate::ExecutionConditionKind::Boolean(_)
                        )
            })
        {
            roots.insert(place.root.clone());
        }
    }

    let collected = collected.unwrap_or_else(|| roots.clone());

    (Some(roots), Some(collected))
}

/// Join possible contents over the initialized predecessors. Missing storage
/// contributes no value, whereas unknown data remains a conservative value.
/// Also returns whether each predecessor holds a value at the place.
fn join_current_value<'contents>(
    left: (&ExecutionState, &ExecutionCondition, &ValueAvailability),
    right: (&ExecutionState, &ExecutionCondition, &ValueAvailability),
    place: &crate::ExecutionPlace,
    join: ExecutionJoin,
    contents: impl FnOnce() -> &'contents BTreeMap<ExecutionCondition, ExecutionCondition>,
    facts: &mut Vec<(ExecutionCondition, bool)>,
) -> (CurrentValue, [bool; 2]) {
    let site = join.observation_site();

    let result = || {
        site.map(|site| {
            if let Some(identity) = join.published_identity(place) {
                return identity;
            }

            if let Some((_, owner)) = super::super::joins::common_current_owner(left.1, right.1) {
                let shared = owner.with_snapshots(contents());

                if shared != owner {
                    return shared;
                }
            }

            joined_observation(site, place)
        })
    };

    // A predecessor whose storage is absent, or whose owner holds another variant, holds no value here. The other
    // predecessor's value is the joined value.
    let (value, held) = if *left.2 == ValueAvailability::Absent {
        (right.1.clone(), [false, *right.2 != ValueAvailability::Absent])
    } else if *right.2 == ValueAvailability::Absent {
        (left.1.clone(), [true, false])
    } else if left.1 == right.1 {
        (left.1.clone(), [true, true])
    } else {
        match (inactive_place(left.0, place), inactive_place(right.0, place)) {
            (true, false) => (right.1.clone(), [false, true]),
            (false, true) => (left.1.clone(), [true, false]),
            _ => (
                common_components(
                    left.1,
                    right.1,
                    result(),
                    (
                        &left.0.proofs.ordinary_proof(&left.0.assumptions),
                        &right.0.proofs.ordinary_proof(&right.0.assumptions),
                    ),
                    facts,
                    &mut { ExecutionCondition::WORK_LIMIT },
                ),
                [true, true],
            ),
        }
    };

    let value = match (join, site) {
        (ExecutionJoin::LoopHeader(_), Some(site)) => {
            let sources = [left, right].map(|(state, value, availability)| {
                (
                    state,
                    value.clone(),
                    *availability == ValueAvailability::Absent || inactive_place(state, place),
                )
            });

            name_retained_data(value, sources, joined_observation(site, place))
        }
        _ => value,
    };

    let availability = if left.2 == right.2 {
        left.2.clone()
    } else if matches!(left.2, ValueAvailability::Unknown) || matches!(right.2, ValueAvailability::Unknown) {
        ValueAvailability::Unknown
    } else if let Some(selector) = join.retained_selector()
        && matches!(
            (left.2, right.2),
            (ValueAvailability::Present, ValueAvailability::Absent)
                | (ValueAvailability::Absent, ValueAvailability::Present)
        )
    {
        // The evaluated selection also describes which retained payload exists.
        let guard = if *left.2 == ValueAvailability::Present {
            selector.clone()
        } else {
            ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![selector.clone()])
        };

        ValueAvailability::Guarded(guard)
    } else {
        ValueAvailability::Guarded(ExecutionCondition::new(crate::ExecutionConditionKind::InitializedSnapshot(
            place.clone(),
            std::sync::Arc::new(
                site.map_or_else(|| ExecutionCondition::boolean(true), |site| joined_observation(site, place)),
            ),
            std::sync::Arc::new(value.owner_identity().clone()),
        )))
    };

    (CurrentValue { value, availability }, held)
}

/// A loop header keeps data that only one path has. An earlier iteration can have stored that data, and it would
/// describe the values of that iteration with names that now belong to other values. It gets a name of its own instead.
fn name_retained_data(
    value: ExecutionCondition,
    sources: [(&ExecutionState, ExecutionCondition, bool); 2],
    name: ExecutionCondition,
) -> ExecutionCondition {
    let retained = sources[0].2 != sources[1].2;

    if !retained && sources[0].1 == sources[1].1 {
        return value;
    }

    let projections = value.component_projections();

    if projections.is_empty() {
        let data = value.nullable_payload_snapshot().unwrap_or(&value);

        // Constants don't describe other values.
        if !retained || data.computed_value().roots() == 0 {
            return value;
        }

        return match data.storage_contents() {
            Some((owner, _)) => ExecutionCondition::scalar_observation(owner.clone(), name),
            None if data.ownership_identity().is_none() => ExecutionCondition::opaque_scalar(name),
            None => value,
        };
    }

    projections.into_iter().fold(value, |value, field| {
        let sources = sources.clone().map(|(state, source, missing)| {
            let missing = missing
                || crate::execution_guarantees::inactive_component(
                    &source,
                    field,
                    &state.proofs.ordinary_proof(&state.assumptions),
                );

            (state, source.project(field), missing)
        });

        let component = value.clone().project(field);
        let named = name_retained_data(component.clone(), sources, name.clone().project(field));

        if named == component {
            value
        } else {
            value.with_component(&[field], named)
        }
    })
}

/// Whether an owner of this place holds another variant, so the place contributes no value.
fn inactive_place(state: &ExecutionState, place: &crate::ExecutionPlace) -> bool {
    place.projections.iter().enumerate().any(|(length, projection)| {
        let owner = crate::ExecutionPlace {
            projections: place.projections[..length].into(),
            ..place.clone()
        };

        owner.value_in(&state.current).is_some_and(|owner| {
            crate::execution_guarantees::inactive_component(
                &owner,
                *projection,
                &state.proofs.ordinary_proof(&state.assumptions),
            )
        })
    })
}

/// Copies that receive the same value on both paths share the name that this join creates for their contents.
/// Each copy keeps its own owner.
fn share_joined_contents(
    value: ExecutionCondition,
    sources: [&ExecutionCondition; 2],
    created: &ExecutionCondition,
    names: &mut BTreeMap<[ExecutionCondition; 2], ExecutionCondition>,
) -> ExecutionCondition {
    let crate::ExecutionConditionKind::Observation { owner, contents, kind: ObservationKind::Scalar } = value.kind()
    else {
        return value;
    };

    let name = match contents.kind() {
        crate::ExecutionConditionKind::ScalarValue(name) => name,
        _ => contents,
    };

    // Any other name can already describe the contents of another place.
    if name.as_ref() != created {
        return value;
    }

    let shared = names
        .entry(sources.map(|source| joined_proof_value(source).clone()))
        .or_insert_with(|| contents.as_ref().clone());

    ExecutionCondition::scalar_observation(owner.as_ref().clone(), shared.clone())
}

fn join_current_truth(
    left: (&ExecutionCondition, &ExecutionState),
    right: (&ExecutionCondition, &ExecutionState),
    joined: &ExecutionCondition,
    facts: &mut Vec<(ExecutionCondition, bool)>,
) {
    if left.0 == right.0 || *joined == ExecutionCondition::unknown() {
        return;
    }

    let [Some(left), Some(right)] =
        [left, right].map(|(value, state)| value.prove_ordinary(&state.assumptions, Some(&state.proofs)))
    else {
        return;
    };

    if left == right {
        facts.push((joined.clone(), left));
    }
}
