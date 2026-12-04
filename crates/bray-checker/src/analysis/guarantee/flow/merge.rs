use crate::execution_guarantees::{ExecutionJoinSite, ExecutionSubstitution, SnapshotSubstitution};
use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use std::collections::BTreeMap;

use crate::execution_guarantees::common_components;
use bray_base::{Difference, PersistentMap};

use crate::execution_guarantees::ExecutionCondition;

use super::super::super::id::AnalysisBlockId;
use super::super::state::ExecutionState;
use super::super::current::{CurrentValue, ValueAvailability};

/// Control-flow identity and any actual selector supplied by a structured join.
#[derive(Clone, Copy)]
pub(in crate::analysis) enum ExecutionJoin<'a> {
    Boundary,
    Selection(&'a ExecutionCondition),
    Block(AnalysisBlockId),
    LoopHeader(AnalysisBlockId),
    Production(bray_bound_tree::BoundExpressionId),
    Result {
        expression: bray_bound_tree::BoundExpressionId,
        sources: [&'a ExecutionCondition; 2],
        root: &'a ExecutionCondition,
        published: Option<&'a crate::ExecutionPlace>,
    },
}

impl From<Option<AnalysisBlockId>> for ExecutionJoin<'_> {
    fn from(block: Option<AnalysisBlockId>) -> Self {
        block.map_or(Self::Boundary, Self::Block)
    }
}

impl<'result> ExecutionJoin<'result> {
    pub(super) fn retained_selector(self) -> Option<&'result ExecutionCondition> {
        match self {
            Self::Selection(selector)
                if !selector.contains_unknown() && !selector.contains_trusted()
                    && !selector.observes_live(None) => Some(selector),
            _ => None,
        }
    }

    pub(in crate::analysis) fn incoming_block(graph: &super::super::super::model::ControlFlowGraph, block: AnalysisBlockId) -> Self {
        if graph.is_loop_header(block) { Self::LoopHeader(block) } else { Self::Block(block) }
    }

    fn block(self) -> Option<AnalysisBlockId> {
        match self {
            Self::Block(block) | Self::LoopHeader(block) => Some(block),
            Self::Boundary | Self::Selection(_) | Self::Production(_) | Self::Result { .. } => None,
        }
    }

    fn joins_private_result(self, expression: bray_bound_tree::BoundExpressionId) -> bool {
        self.block().is_some() || matches!(self, Self::Production(produced) if produced == expression)
    }

    fn explicit_result(self) -> Option<bray_bound_tree::BoundExpressionId> {
        match self {
            Self::Result { expression, .. } => Some(expression),
            _ => None,
        }
    }

    fn result_inputs<'state>(
        self,
        expression: bray_bound_tree::BoundExpressionId,
        states: [&'state ExecutionState; 2],
    ) -> [Option<&'state ExecutionCondition>; 2]
    where
        'result: 'state,
    {
        if let Self::Result { expression: produced, sources, .. } = self
            && expression == produced {
            return sources.map(Some);
        }

        states.map(|state| state.pending_results.get(&expression))
    }

    fn observation_site(self) -> Option<ExecutionJoinSite> {
        match self {
            Self::Block(block) | Self::LoopHeader(block) => Some(ExecutionJoinSite::Block(
                block.unit(),
                u32::try_from(block.to_index().expect("flow block has an index")).expect("flow block index fits"),
            )),
            Self::Result { expression, .. } => Some(ExecutionJoinSite::Publication(expression)),
            Self::Boundary | Self::Selection(_) | Self::Production(_) => None,
        }
    }
}

pub(in crate::analysis) fn merge(
    target: &mut Option<ExecutionState>,
    incoming: &Option<ExecutionState>,
    join: ExecutionJoin,
) -> bool {
    let Some(incoming) = incoming else {
        return false;
    };

    let Some(target) = target else {
        // The first reachable predecessor supplies an independently owned flow environment.
        *target = Some(incoming.clone());

        return true;
    };

    join_states(target, incoming, join)
}

pub(super) fn join_states(target: &mut ExecutionState, incoming: &ExecutionState, join: ExecutionJoin) -> bool {
    let (incoming_joined, mut changed) = join_observations(target, incoming, join);

    let incoming = &incoming_joined;

    changed |= target.completion_dependencies.union_with(&incoming.completion_dependencies);

    // Intersection reports changed retained evidence. It can also edit values in place without a report.
    let entries = target.entries.differences(&incoming.entries).into_iter().filter_map(|difference| match difference {
        Difference::Left(..) => None,
        Difference::Right(site, evidence) => Some((*site, evidence.clone(), true)),
        Difference::Both(site, previous, evidence) => {
            let mut intersected = previous.clone();
            let reported = std::sync::Arc::make_mut(&mut intersected).intersect(evidence, &target.proofs);

            (reported || intersected != *previous).then_some((*site, intersected, reported))
        }
    }).collect::<Vec<_>>();

    for (site, evidence, reported) in entries {
        changed |= reported;
        target.entries.insert(site, evidence);
    }

    let before = target.assumptions.clone();

    // A loop header widens incoming path history. The shared and independently
    // proved join facts above still describe the current iteration's values.
    let alternatives = (!matches!(join, ExecutionJoin::LoopHeader(_)))
        .then(|| super::joins::ordinary_alternatives(&target.assumptions, &incoming.assumptions));

    changed |= target.trust_boundaries.intersect_with(&incoming.trust_boundaries);

    target.assumptions.intersect_with(&incoming.assumptions);

    if let Some(alternatives) = alternatives
        && !matches!(alternatives.kind(), crate::ExecutionConditionKind::Boolean(_) | crate::ExecutionConditionKind::Unknown)
    {
        alternatives.assume(true, &mut target.assumptions);
    }

    changed |= before != target.assumptions;

    // Proven truth is intersected below; retain every possible carrier obligation.
    let witnesses = target.witnesses.differences(&incoming.witnesses).into_iter().filter_map(|difference| match difference {
        Difference::Left(..) => None,
        Difference::Right(carrier, witness) => Some((carrier.clone(), std::sync::Arc::clone(witness))),
        Difference::Both(carrier, previous, witness) => {
            let mut merged = std::sync::Arc::clone(previous);

            merged.merge(witness).then(|| (carrier.clone(), merged))
        }
    }).collect::<Vec<_>>();

    changed |= !witnesses.is_empty();
    target.witnesses.extend(witnesses);

    changed |= target.trusted_assumptions.intersect_with(&incoming.trusted_assumptions);

    changed |= target.merge_allocation_owners(incoming);

    changed |= merge_values(&mut target.expressions, &incoming.expressions);
    changed |= merge_values(&mut target.pending_results, &incoming.pending_results);

    if target.entry_check != incoming.entry_check
        && let Some((_, guard)) = &mut target.entry_check
        && !guard.is_unknown()
    {
        *guard = ExecutionCondition::unknown();
        changed = true;
    }

    if let Some((site, failure)) = &incoming.admitted_failure {
        if let Some((previous_site, previous)) = &mut target.admitted_failure {
            assert_eq!(site, previous_site, "a suspension joins the same admitted attempt");

            if !std::sync::Arc::ptr_eq(previous, failure) {
                changed |= join_states(std::sync::Arc::make_mut(previous), failure, join);
            }
        } else {
            target.admitted_failure = incoming.admitted_failure.clone();
            changed = true;
        }
    }

    changed
}

fn join_observations<'a>(
    target: &mut ExecutionState,
    incoming: &'a ExecutionState,
    join: ExecutionJoin,
) -> (std::borrow::Cow<'a, ExecutionState>, bool) {
    let mut changed = false;
    let mut incoming_joined = std::borrow::Cow::Borrowed(incoming);

    let mut left = BTreeMap::new();
    let mut right = BTreeMap::new();
    let mut left_identities = BTreeMap::new();
    let mut right_identities = BTreeMap::new();
    let mut joined_values = BTreeMap::new();

    let changed_carrier_evidence = matches!(join, ExecutionJoin::Selection(_))
        && (!target.witnesses.is_empty() || !incoming.witnesses.is_empty())
        && (target.witnesses != incoming.witnesses || target.trusted_assumptions != incoming.trusted_assumptions);

    let mut joins = join.explicit_result().is_some() || changed_carrier_evidence;

    let mut results = Vec::new();
    let mut joined_facts = Vec::new();

    let mut availability = BTreeMap::new();
    let mut availability_guards = std::collections::BTreeSet::new();
    let mut availability_facts = Vec::new();

    let published = match join {
        ExecutionJoin::Result { published, .. } => published,
        _ => None,
    };

    let observed = target
        .current
        .keys()
        .chain(incoming.current.keys())
        .chain(published)
        .collect::<std::collections::BTreeSet<_>>();

    let contents = std::cell::OnceCell::new();
    let mut names = BTreeMap::new();
    let unknown = ExecutionCondition::unknown();

    let slots = predecessor_slots(target, incoming, &observed);

    let (joined_places, collected_places) = proportional_places(&slots, join, &target.pending_results, &incoming.pending_results);

    for (place, [left_value, right_value], [left_available, right_available]) in slots {
        if !joined_places.as_ref().is_none_or(|places| places.contains(&place.root)) { continue; }

        let value = left_value.as_ref().unwrap_or(&unknown);
        let other = right_value.as_ref().unwrap_or(&unknown);

        let slot = join_current_value(
            (target, value, &left_available), (incoming, other, &right_available),
            place, join,
            || contents.get_or_init(|| super::joins::current_content_identities(target, incoming, &observed, join.observation_site())),
            &mut joined_facts,
        );

        let joined = match join.observation_site() {
            // The next iteration reuses the names of a loop header. A copy that keeps its value needs its own name.
            Some(site) if !matches!(join, ExecutionJoin::LoopHeader(_))
                && left_available != ValueAvailability::Absent && right_available != ValueAvailability::Absent =>
                share_joined_contents(slot.value, [value, other], &joined_observation(site, place), &mut names),
            _ => slot.value,
        };

        let available = slot.availability;

        if left_available != right_available
            && let ValueAvailability::Guarded(guard) = &available
        {
            availability_facts.push((guard.clone(), left_available, right_available));

            if let Some((_, owner)) = joined.ownership_identity() {
                availability_guards.insert((owner.clone(), guard.clone()));
            }
        }

        joins |= target.current.availability(place) != available
            || incoming.current.availability(place) != available;

        availability.insert(place.clone(), available);

        join_current_truth((value, target), (other, incoming), &joined, &mut joined_facts);

        joins |= left_value.as_ref() != Some(&joined) || right_value.as_ref() != Some(&joined);

        // A place sorts after its ancestors. Complete those snapshots before renaming predicates.
        super::super::state::update_parent_observations(&mut joined_values, place, &joined);
        joined_values.insert(place.clone(), joined);
    }

    let pending_results = target
        .pending_results
        .keys()
        .chain(incoming.pending_results.keys())
        .copied()
        .filter(|expression| join.joins_private_result(*expression))
        .chain(join.explicit_result())
        .collect::<std::collections::BTreeSet<_>>();

    // A join that leaves current and private values in place has no rewrite to prepare.
    let rewrite = joins || !pending_results.is_empty();

    let (stable_values, stable_identities) = if rewrite {
        stable_observations(target, incoming)
    } else {
        Default::default()
    };

    // Availability is evidence about the predecessor's actual initialized storage,
    // independent of the contents or any authority carried by that storage.
    for (guard, left, right) in availability_facts {
        assume_availability(target, &guard, left);
        assume_availability(incoming_joined.to_mut(), &guard, right);
    }

    let mut owned_results = joined_current_owners(target, incoming, published, &joined_values);

    if rewrite {
        for (state, values, identities) in [
            (&*target, &mut left, &mut left_identities),
            (incoming, &mut right, &mut right_identities),
        ] {
            current_replacements(state, &joined_values, &stable_values, &stable_identities, values, identities);
        }
    }

    for expression in pending_results {
        if let Some(place) = published {
            let joined = joined_values.get(place).expect("the published result has a joined storage value");

            results.push((expression, joined.clone()));
            continue;
        }

        let [value, other] = join.result_inputs(expression, [target, incoming])
            .map(|source| source.unwrap_or(&unknown));

        let root = match join {
            ExecutionJoin::Result { root, .. } => root.clone(),
            _ => ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)),
        };

        let joined = common_components(
            value,
            other,
            Some(root),
            (&target.proofs.ordinary_proof(&target.assumptions), &incoming.proofs.ordinary_proof(&incoming.assumptions)),
            &mut joined_facts,
            &mut { ExecutionCondition::WORK_LIMIT },
        );

        joins |= value != &joined || other != &joined;

        result_replacements(
            value,
            &joined,
            &stable_values,
            &stable_identities,
            &mut left,
            &mut left_identities,
        );

        result_replacements(
            other,
            &joined,
            &stable_values,
            &stable_identities,
            &mut right,
            &mut right_identities,
        );

        if join.explicit_result().is_some() || value != other
            || target.owned_results.get(value) != incoming.owned_results.get(other) {
            owned_results.insert(
                joined.clone(),
                super::witnesses::owned_alternatives((target, value), (incoming, other), &joined),
            );
        }

        results.push((expression, joined));
    }

    if joins {
        if matches!(join, ExecutionJoin::LoopHeader(_)) {
            forget_replaced_values(target, &joined_values, &mut left);
            forget_replaced_values(incoming, &joined_values, &mut right);
        }

        if join.explicit_result().is_some() {
            // Stable current observations keep their identities across result publication.
            for value in stable_values {
                left.insert(value.clone(), value.clone());
                right.insert(value.clone(), value);
            }

            for value in stable_identities {
                left_identities.insert(value.clone(), value.clone());
                right_identities.insert(value.clone(), value);
            }
        }

        let left_substitution = ExecutionSubstitution::new(&left, &left_identities);
        let right_substitution = ExecutionSubstitution::new(&right, &right_identities);

        joined_facts.extend(common_join_conditions(
            (target, &left_substitution), (incoming, &right_substitution), &joined_values,
        ));

        let conditional = super::witnesses::conditional_facts(
            (target, &left_substitution),
            (incoming_joined.as_ref(), &right_substitution),
            &joined_values,
            results.iter().filter(|_| published.is_none()).map(|(expression, joined)| (
                join.result_inputs(*expression, [target, incoming]),
                joined,
            )),
            &availability_guards,
            match join { ExecutionJoin::Selection(condition) => Some(condition), _ => None },
            collected_places.as_ref(),
            &mut joined_facts,
        );

        target.join_values(&left_substitution, true);

        let incoming = incoming_joined.to_mut();

        // The joined storage is assembled separately. Only the incoming
        // predecessor's surviving evidence and evaluated values are read below.
        incoming.join_values(&right_substitution, false);

        super::witnesses::retain_conditional_guarantees(target, incoming, &conditional);

        for (condition, holds) in joined_facts {
            condition.clone().assume(holds, &mut target.assumptions);
            condition.assume(holds, &mut incoming.assumptions);
        }

        changed |= publish_joined_values(target, incoming, joined_values, availability, results);
    }

    for (value, ownership) in owned_results {
        changed |= target.owned_results.insert(value, ownership);
    }

    (incoming_joined, changed)
}

type PredecessorSlot<'a> = (&'a crate::ExecutionPlace, [Option<ExecutionCondition>; 2], [ValueAvailability; 2]);

/// Each observed place's value and resolved availability in both predecessors.
fn predecessor_slots<'a>(
    target: &ExecutionState,
    incoming: &ExecutionState,
    observed: &std::collections::BTreeSet<&'a crate::ExecutionPlace>,
) -> Vec<PredecessorSlot<'a>> {
    observed.iter().map(|&place| {
        if target.current.shares_root(&incoming.current, place) {
            // A shared root holds the same slot. Only a guarded availability can resolve differently.
            let value = place.value_in(&target.current);
            let availability = target.current.availability(place);

            let available = match availability {
                ValueAvailability::Guarded(_) => [
                    resolve_availability(target, &availability), resolve_availability(incoming, &availability),
                ],
                _ => [availability.clone(), availability],
            };

            return (place, [value.clone(), value], available);
        }

        let values = [place.value_in(&target.current), place.value_in(&incoming.current)];
        let available = [resolved_availability(target, place), resolved_availability(incoming, place)];

        (place, values, available)
    }).collect()
}

type JoinedRoots = Option<std::collections::BTreeSet<crate::PlaceRoot>>;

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
    if matches!(join, ExecutionJoin::Result { published: Some(_), .. }) { return (None, None); }

    let unchanged = |values: &[Option<ExecutionCondition>; 2], available: &[ValueAvailability; 2]| {
        values[0] == values[1] && available[0] == available[1]
    };

    // A changed value without identified roots can occur inside any value.
    let rooted = |value: &ExecutionCondition| if value.roots() == 0 { u64::MAX } else { value.roots() };

    let mut roots = std::collections::BTreeSet::new();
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
        if unchanged(values, available) && values[0].as_ref().is_some_and(|value| value.may_contain(changed) || value.roots() == 0
            && !matches!(value.kind(), crate::ExecutionConditionKind::Unknown | crate::ExecutionConditionKind::Literal(_)
                | crate::ExecutionConditionKind::Boolean(_)))
        {
            roots.insert(place.root.clone());
        }
    }

    let collected = collected.unwrap_or_else(|| roots.clone());

    (Some(roots), Some(collected))
}

fn joined_current_owners(
    target: &ExecutionState,
    incoming: &ExecutionState,
    published: Option<&crate::ExecutionPlace>,
    joined_values: &BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
) -> super::super::ownership::OwnedResults {
    let mut owners = super::super::ownership::OwnedResults::default();

    for (place, joined) in joined_values {
        if *joined == ExecutionCondition::unknown() { continue; }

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
            super::witnesses::owned_alternatives((target, &left), (incoming, &right), joined)
        };

        owners.insert(joined.clone(), ownership);
    }

    owners
}

fn publish_joined_values(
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

/// Join possible contents over the initialized predecessors. Missing storage
/// contributes no value, whereas unknown data remains a conservative value.
fn join_current_value<'contents>(
    left: (&ExecutionState, &ExecutionCondition, &ValueAvailability),
    right: (&ExecutionState, &ExecutionCondition, &ValueAvailability),
    place: &crate::ExecutionPlace,
    join: ExecutionJoin,
    contents: impl FnOnce() -> &'contents BTreeMap<ExecutionCondition, ExecutionCondition>,
    facts: &mut Vec<(ExecutionCondition, bool)>,
) -> CurrentValue {
    let site = join.observation_site();

    let result = || site.map(|site| {
        if let ExecutionJoin::Result { root, published: Some(published), .. } = join
            && published.contains(place)
        {
            return place.projections[published.projections.len()..].iter().copied()
                .fold(root.clone(), ExecutionCondition::project);
        }

        if let Some((_, owner)) = super::joins::common_current_owner(left.1, right.1) {
            let shared = owner.with_snapshots(contents());

            if shared != owner { return shared; }
        }

        joined_observation(site, place)
    });

    let value = if *left.2 == ValueAvailability::Absent {
        right.1.clone()
    } else if *right.2 == ValueAvailability::Absent || left.1 == right.1 {
        left.1.clone()
    } else {
        match (inactive_place(left.0, place), inactive_place(right.0, place)) {
            (true, false) => right.1.clone(),
            (false, true) => left.1.clone(),
            _ => common_components(left.1, right.1, result(), (&left.0.proofs.ordinary_proof(&left.0.assumptions), &right.0.proofs.ordinary_proof(&right.0.assumptions)), facts,
                &mut { ExecutionCondition::WORK_LIMIT }),
        }
    };

    let value = match (join, site) {
        (ExecutionJoin::LoopHeader(_), Some(site)) => {
            let sources = [left, right].map(|(state, value, availability)| (state, value.clone(),
                *availability == ValueAvailability::Absent || inactive_place(state, place)));

            name_retained_data(value, sources, joined_observation(site, place))
        }
        _ => value,
    };

    let availability = if left.2 == right.2 {
        left.2.clone()
    } else if matches!(left.2, ValueAvailability::Unknown) || matches!(right.2, ValueAvailability::Unknown) {
        ValueAvailability::Unknown
    } else if let Some(selector) = join.retained_selector()
        && matches!((left.2, right.2),
            (ValueAvailability::Present, ValueAvailability::Absent)
            | (ValueAvailability::Absent, ValueAvailability::Present))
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
            place.clone(), std::sync::Arc::new(site.map_or_else(|| ExecutionCondition::boolean(true), |site| joined_observation(site, place))),
            std::sync::Arc::new(value.owner_identity().clone()),
        )))
    };

    CurrentValue { value, availability }
}

/// A loop header keeps data that only one path has. An earlier iteration can have stored that data, and it would
/// describe the values of that iteration with names that now belong to other values. It gets a name of its own instead.
fn name_retained_data(
    value: ExecutionCondition,
    sources: [(&ExecutionState, ExecutionCondition, bool); 2],
    name: ExecutionCondition,
) -> ExecutionCondition {
    let retained = sources[0].2 != sources[1].2;

    if !retained && sources[0].1 == sources[1].1 { return value; }

    let projections = value.component_projections();

    if projections.is_empty() {
        let data = value.nullable_payload_snapshot().unwrap_or(&value);

        // Constants don't describe other values.
        if !retained || data.computed_value().roots() == 0 { return value; }

        return match data.storage_contents() {
            Some((owner, _)) => ExecutionCondition::scalar_observation(owner.clone(), name),
            None if data.ownership_identity().is_none() => ExecutionCondition::opaque_scalar(name),
            None => value,
        };
    }

    projections.into_iter().fold(value, |value, field| {
        let sources = sources.clone().map(|(state, source, missing)| {
            let missing = missing || crate::execution_guarantees::inactive_component(
                &source, field, &state.proofs.ordinary_proof(&state.assumptions));

            (state, source.project(field), missing)
        });

        let component = value.clone().project(field);
        let named = name_retained_data(component.clone(), sources, name.clone().project(field));

        if named == component { value } else { value.with_component(&[field], named) }
    })
}

/// Whether an owner of this place holds another variant, so the place contributes no value.
fn inactive_place(state: &ExecutionState, place: &crate::ExecutionPlace) -> bool {
    place.projections.iter().enumerate().any(|(length, projection)| {
        let owner = crate::ExecutionPlace { projections: place.projections[..length].into(), ..place.clone() };

        owner.value_in(&state.current).is_some_and(|owner| crate::execution_guarantees::inactive_component(
            &owner, *projection, &state.proofs.ordinary_proof(&state.assumptions)))
    })
}

/// Only independently live objects can prevent rebasing a moved result. Retired
/// storage keeps terminal data, but that snapshot is no longer another owner.
pub(super) fn stable_observations(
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
                if absent(&form.place) { continue; }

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
            let Some(other) = right.current.live_entry(place) else { continue; };

            if absent(place) { continue; }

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

pub(super) fn resolved_availability(state: &ExecutionState, place: &crate::ExecutionPlace) -> ValueAvailability {
    resolve_availability(state, &state.current.availability(place))
}

pub(super) fn resolve_availability(state: &ExecutionState, availability: &ValueAvailability) -> ValueAvailability {
    match availability {
        ValueAvailability::Guarded(guard) => match guard.prove_ordinary(&state.assumptions, Some(&state.proofs)) {
            Some(true) => ValueAvailability::Present,
            Some(false) => ValueAvailability::Absent,
            None => availability.clone(),
        },
        _ => availability.clone(),
    }
}

fn assume_availability(state: &mut ExecutionState, guard: &ExecutionCondition, available: ValueAvailability) {
    let condition = match available {
        ValueAvailability::Present => (guard.clone(), true),
        ValueAvailability::Absent => (guard.clone(), false),
        ValueAvailability::Guarded(previous) if &previous == guard => return,
        ValueAvailability::Guarded(previous) => (
            ExecutionCondition::value_alias(guard.clone(), previous), true,
        ),
        ValueAvailability::Unknown => return,
    };

    condition.0.assume(condition.1, &mut state.assumptions);
}

pub(super) fn joined_observation(site: ExecutionJoinSite, place: &crate::ExecutionPlace) -> ExecutionCondition {
    ExecutionCondition::new(crate::ExecutionConditionKind::Joined(site, place.clone()))
}

/// Copies that receive the same value on both paths share the name that this join creates for their contents.
/// Each copy keeps its own owner.
fn share_joined_contents(
    value: ExecutionCondition,
    sources: [&ExecutionCondition; 2],
    created: &ExecutionCondition,
    names: &mut BTreeMap<[ExecutionCondition; 2], ExecutionCondition>,
) -> ExecutionCondition {
    let crate::ExecutionConditionKind::Observation { owner, contents, kind: ObservationKind::Scalar } = value.kind() else { return value; };

    let name = match contents.kind() {
        crate::ExecutionConditionKind::ScalarValue(name) => name,
        _ => contents,
    };

    // Any other name can already describe the contents of another place.
    if name.as_ref() != created { return value; }

    let shared = names.entry(sources.map(|source| joined_proof_value(source).clone())).or_insert_with(|| contents.as_ref().clone());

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

    let [Some(left), Some(right)] = [left, right].map(|(value, state)| {
        value.prove_ordinary(&state.assumptions, Some(&state.proofs))
    }) else {
        return;
    };

    if left == right {
        facts.push((joined.clone(), left));
    }
}

fn current_replacements(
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

        let value = place
            .value_in(&state.current)
            .unwrap_or_else(ExecutionCondition::unknown);

        result_replacements(&value, joined, stable_values, stable_identities, map, identities);
    }
}

fn common_join_conditions(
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

            let reached = place
                .value_in(&state.current)
                .unwrap_or_else(ExecutionCondition::unknown);

            let input = joined_proof_value(&reached);

            if input != value { insert_replacement(inputs, value, input); }

            if !matches!((
                input).kind(),
                crate::ExecutionConditionKind::Literal(_)
                    | crate::ExecutionConditionKind::Boolean(_)
                    | crate::ExecutionConditionKind::Unknown
            ) {
                let joined = candidates.entry(input.clone()).or_default();

                if !joined.contains(value) { joined.push(value.clone()); }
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

        let names = (0..alternatives).map(|alternative| {
            proposals.iter()
                .map(|(input, joined)| (input.clone(), joined.get(alternative).unwrap_or(&joined[0]).clone()))
                .collect::<BTreeMap<_, _>>()
        }).collect::<Vec<_>>();

        let substitutions = names.iter()
            .map(|names| ExecutionSubstitution::new(names, &no_owners))
            .collect::<Vec<_>>();

        for (condition, holds) in &state.assumptions {
            // A disjunction between values records which branches this predecessor took.
            if matches!(condition.kind(), crate::ExecutionConditionKind::Operation(bray_bound_tree::BoundOperator::LogicalOr, _))
                && !condition.observes_one_value() { continue; }

            let mut first = None;

            for substitution in &substitutions {
                let proposed = substitution.value(condition);

                // No value in this fact has another joined name.
                if first.as_ref() == Some(&proposed) { break; }

                first.get_or_insert_with(|| proposed.clone());

                let proposal = (proposed, *holds);

                // The join keeps a fact that both predecessors hold and no rename changes.
                let kept = [(left, left_renames), (right, right_renames)].into_iter().all(|(state, renames)|
                    state.assumptions.contains(&proposal) && renames.value(&proposal.0) == proposal.0);

                if !kept { candidates.insert(proposal); }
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

                    let proven = instantiated
                        .prove_ordinary(&state.assumptions, Some(&state.proofs));

                    proven == Some(*holds)
                })
        })
        .collect()
}

fn joined_proof_value(value: &ExecutionCondition) -> &ExecutionCondition {
    if value.observation_kind() == Some(ObservationKind::Scalar) { value.computed_value() } else { value }
}

pub(super) fn result_replacements(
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

    if value == joined.owner_identity() && !matches!(joined.kind(), crate::ExecutionConditionKind::Observation { kind: ObservationKind::Owned | ObservationKind::Reference, .. })
        || joined == &ExecutionCondition::unknown()
        || matches!((
            value).kind(),
            crate::ExecutionConditionKind::Literal(_)
                | crate::ExecutionConditionKind::Boolean(_)
                | crate::ExecutionConditionKind::Unknown
        )
    {
        return;
    }

    if value.ownership_identity().is_some_and(|(_, owner)| owner.observation_path().is_some())
        && joined.ownership_identity().is_some_and(|(_, owner)| owner.observation_path().is_some())
    {
        borrowed_replacements(value, joined, stable_values, values);
    }

    let contents = value.value_inside_capture();

    if let crate::ExecutionConditionKind::Present(payload) = contents.kind() {
        if !stable_values.contains(value) {
            insert_replacement(values, value, joined);
        }

        let joined_contents = joined.value_inside_capture();

        if contents != value && !stable_values.contains(contents) {
            insert_replacement(values, contents, joined_contents);
        }

        if !stable_values.contains(contents) && contents != joined_contents {
            // A reference to the entire present wrapper can share its payload's
            // owner. Rename the exact reference without renaming the owner twice.
            borrowed_replacements(contents, joined_contents, stable_values, values);
        }

        // Presence wraps the payload's existing owner. Move that owner to the
        // selected payload, never to both the nullable root and its child.
        result_replacements(payload, &joined_contents.clone().project(bray_bound_tree::StorageProjection::NullableValue),
            stable_values, stable_identities, values, identities);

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
    if let (Some((role, owner)), Some((joined_role, joined_owner))) = (value.ownership_identity(), joined.ownership_identity())
        && role == joined_role
    {
        if owner != value && owner != joined_owner
            && !stable_values.contains(owner) && !stable_identities.contains(owner)
        {
            insert_replacement(values, owner, joined_owner);
        }

        if owner != joined_owner && !stable_identities.contains(owner) {
            insert_replacement(identities, owner, joined_owner);
        }
    }

    match value.kind() {
        crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Owned | ObservationKind::Reference, .. } => {
            let source = value.current_referent().unwrap_or(contents);

            let joined = joined.current_referent().unwrap_or_else(|| match joined.kind() {
                crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Owned | ObservationKind::Reference, .. } => contents.as_ref(),
                _ => joined,
            });

            result_replacements(source, joined, stable_values, stable_identities, values, identities);
        }
        _ => {
            let mut projections = value.component_projections();

            projections.extend(joined.component_projections());

            for field in projections {
                result_replacements(
                    &value.clone().project(field), &joined.clone().project(field),
                    stable_values, stable_identities, values, identities,
                );
            }
        }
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
    // value rewrite still carries the full snapshot for storage consumers.
    if observation != source && !observation.contains_unknown() && !stable.contains(&observation) {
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
    let Some(remaining) = budget.checked_sub(1) else { return; };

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
        && !matches!(source.kind(), crate::ExecutionConditionKind::Unknown | crate::ExecutionConditionKind::Literal(_) | crate::ExecutionConditionKind::Boolean(_))
    {
        // Rebase actual reached data, without replacing any carrier identity.
        insert_replacement(values, source, joined);
    }

    let mut projections = source.component_projections();

    projections.extend(joined.component_projections());

    for field in projections {
        reached_data_replacements(&source.clone().project(field), &joined.clone().project(field),
            stable_values, values, budget);
    }
}

/// A loop header reuses its joined names in every iteration. A predecessor that now holds another value
/// can still have facts about the earlier value with that name, which must not apply to the new one.
fn forget_replaced_values(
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

    if source == joined { return; }

    let mut projections = source.component_projections();

    projections.extend(joined.component_projections());

    if projections.is_empty() {
        if joined.roots() != 0 { values.entry(joined.clone()).or_insert_with(ExecutionCondition::unknown); }

        return;
    }

    for field in projections {
        forget_replaced_data(&source.clone().project(field), &joined.clone().project(field), values);
    }
}

/// Values that differ between predecessors become unknown, as do values only one predecessor has.
fn merge_values<K: Ord + Clone + std::hash::Hash>(
    target: &mut PersistentMap<K, ExecutionCondition>,
    incoming: &PersistentMap<K, ExecutionCondition>,
) -> bool {
    let unknown = target.differences(incoming).into_iter().filter_map(|difference| match difference {
        Difference::Left(key, value) | Difference::Both(key, value, _) => (!value.is_unknown()).then(|| key.clone()),
        Difference::Right(key, _) => Some(key.clone()),
    }).collect::<Vec<_>>();

    let changed = !unknown.is_empty();

    target.extend(unknown.into_iter().map(|key| (key, ExecutionCondition::unknown())));

    changed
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
        use crate::ExecutionPlace;
        use crate::ExecutionConditionKind::Input;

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

        let published = BTreeMap::from([
            (place(0), joined.clone()),
            (place(1), left_value.clone()),
        ]);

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
    fn copies_with_shared_contents_keep_their_own_evidence() {
        use bray_bound_tree::BoundUnitId;

        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let [first, second] = [0, 1].map(crate::ExecutionPlace::slot);

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");
        let substitution = crate::test_support::empty_substitution(predicate.into());

        let claim = |value: &ExecutionCondition| ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(
            std::sync::Arc::new(ExecutionCondition::predicate(predicate.into(), substitution, vec![value.clone().borrowed()])),
        ));

        let [mut left, right] = [2, 3].map(|contents| {
            let mut state = ExecutionState::default();

            for (place, owner) in [(&first, 4), (&second, 5)] {
                state.assign(place.clone(), ExecutionCondition::scalar_observation(input(owner), input(contents)));
            }

            let value = state.current.live_value(&first).expect("the first copy is initialized");

            state.carry_guarantee(value.clone(), claim(&value));
            state.assume_contract_condition(claim(&value));

            state
        });

        let block = super::AnalysisBlockId::from_slot(BoundUnitId::new(0), 1);

        super::join_states(&mut left, &right, super::ExecutionJoin::Block(block));

        let [first, second] = [first, second].map(|place| left.current.live_value(&place).expect("both paths initialize the copies"));

        assert_eq!(first.computed_value(), second.computed_value());
        assert_ne!(first.owner_identity(), second.owner_identity());
        assert_eq!(left.proof().prove_trusted(&claim(&first)), Some(true));
        assert_ne!(left.proof().prove_trusted(&claim(&second)), Some(true));
    }

    #[test]
    fn copies_do_not_share_a_name_that_already_exists() {
        use crate::ExecutionPlace;
        use super::{AnalysisBlockId, ExecutionJoin, joined_observation};

        let block = ExecutionJoin::Block(AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1));

        let [retired, copy, other] = [0, 1, 2].map(ExecutionPlace::slot);

        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        // An earlier iteration of this join created the name.
        let existing = joined_observation(block.observation_site().expect("a block names its joins"), &retired);

        let predecessor = |contents: [&ExecutionCondition; 3]| {
            let mut state = ExecutionState::default();

            for ((place, owner), contents) in [(&retired, 3), (&copy, 4), (&other, 5)].into_iter().zip(contents) {
                state.assign(place.clone(), ExecutionCondition::scalar_observation(input(owner), contents.clone()));
            }

            state
        };

        let mut left = predecessor([&input(6), &input(6), &existing]);
        let right = predecessor([&existing; 3]);

        left.current.retire(&retired);

        super::join_states(&mut left, &right, block);

        let [copy, other] = [copy, other].map(|place| left.current.live_value(&place).expect("both paths initialize the copies"));

        assert_ne!(copy.computed_value(), other.computed_value());
    }

    #[test]
    fn terminal_snapshots_do_not_rename_joined_conditions() {
        use bray_bound_tree::BoundOperator;
        use bray_symbols::{ConstantValueData, ConstantValueKind, IntegerConstant};
        use crate::ExecutionPlace;
        use crate::ExecutionConditionKind::{Input, Literal, Operation};

        let place = |ordinal| ExecutionPlace::slot(ordinal);

        let integer = |value| {
            ExecutionCondition::new(Literal(std::sync::Arc::new(ConstantValueData::new(
                crate::test_support::error_type(),
                ConstantValueKind::Integer(IntegerConstant::from_u64(value)),
            ))))
        };

        let counter = ExecutionCondition::new(Input(crate::ValueName::initial(&place(1))));

        let equals = |value| ExecutionCondition::new(Operation(
            BoundOperator::Equal,
            vec![counter.clone(), integer(value)].into(),
        ));

        let first = equals(0);

        // Each predecessor retains a retired argument snapshot whose value differs
        // from the other predecessor. Only the counter distinguishes the paths.
        let predecessor = |retired, facts: &[(u64, bool)]| {
            let mut state = ExecutionState::default();

            let retired = super::CurrentValue {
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
    fn a_join_reports_changed_current_storage_before_it_stabilizes() {
        use crate::ExecutionPlace;
        use crate::ExecutionConditionKind::Input;

        let place = ExecutionPlace::slot(0);

        let predecessor = |ordinal| {
            let mut state = ExecutionState::default();
            let identity = ExecutionCondition::new(Input(crate::ValueName::slot(ordinal)));
            let value = ExecutionCondition::opaque_scalar(identity);

            state.owned_results.insert(value.clone(), Default::default());
            state.assign(place.clone(), value);

            state
        };

        let mut left = predecessor(1);
        let right = predecessor(2);
        let before = left.current.live_value(&place);
        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);
        let join = super::ExecutionJoin::LoopHeader(block);

        assert!(super::join_states(&mut left, &right, join));
        assert_ne!(left.current.live_value(&place), before);
        assert!(!super::join_states(&mut left, &right, join));
    }

    #[test]
    fn loop_headers_forget_conditions_about_earlier_iterations() {
        use bray_bound_tree::StorageProjection;
        use bray_symbols::ConstantValueKind;

        let value = crate::ExecutionPlace::slot(0);
        let stored = crate::ExecutionPlace::slot(1);

        let literal = |kind| ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
            bray_symbols::ConstantValueData::new(crate::test_support::error_type(), kind))));

        let integer = |value| literal(ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(value)));
        let below = |value: ExecutionCondition| ExecutionCondition::operation(bray_bound_tree::BoundOperator::Less, vec![value, integer(2)]);
        let owner = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));
        let header = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);
        let element = StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));

        // The entry leaves the slot empty, or stores a value without a payload.
        let cases = [
            (None, None),
            (None, Some(element)),
            (Some(literal(ConstantValueKind::NullableAbsent)), Some(StorageProjection::NullableValue)),
        ];

        for ((entry, field), observed) in cases.into_iter().flat_map(|case| [(case.clone(), false), (case, true)]) {
            let mut joined = ExecutionState::default();

            joined.assign(value.clone(), ExecutionCondition::scalar_observation(owner(4), integer(5)));

            match entry {
                Some(entry) => joined.assign(stored.clone(), entry),
                None => joined.vacate(stored.clone()),
            }

            for number in [6, 7] {
                let mut next = joined.clone();
                let before = joined.current.live_value(&value).expect("the value is initialized").computed_value().clone();

                next.assign(value.clone(), ExecutionCondition::scalar_observation(owner(4), integer(number)));

                if number == 7 {
                    let condition = |owner| if observed { ExecutionCondition::scalar_observation(owner, below(before)) } else { below(before) };

                    next.assign(stored.clone(), match field {
                        None => condition(owner(5)),
                        Some(StorageProjection::NullableValue) => ExecutionCondition::new(crate::ExecutionConditionKind::Present(
                            std::sync::Arc::new(condition(owner(5).project(StorageProjection::NullableValue))))),
                        Some(field) => ExecutionCondition::constructed(owner(5), [(field, condition(owner(5).project(field)))].into()),
                    });
                }

                super::join_states(&mut joined, &next, super::ExecutionJoin::LoopHeader(header));
            }

            let current = joined.current.live_value(&value).expect("the value is initialized").computed_value().clone();
            let kept = stored.value_in(&joined.current).expect("the loop stored a condition");
            let kept = field.map_or(kept.clone(), |field| kept.project(field));

            let kept = kept.nullable_payload_snapshot().unwrap_or(&kept).computed_value();

            assert!(!kept.is_unknown() && kept != &below(current), "{field:?}: {kept:?}");
        }
    }

    #[test]
    fn joined_owner_witnesses_observe_the_value_published_with_captures() {
        use bray_bound_tree::{BoundUnitId, StorageCapturedValue, StorageIdentity, StoragePath, StoragePlanBuilder, StorageProjection, StorageTarget};
        use bray_symbols::SymbolOrdinal;

        let unit_id = BoundUnitId::new(0);

        let (unit, expressions) = crate::test_support::integer_expression_unit(unit_id, 2);

        let mut storage = StoragePlanBuilder::new(unit_id, unit.key().kind());
        let symbol = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");
        let substitution = crate::test_support::empty_substitution(symbol.into());
        let place = crate::ExecutionPlace::slot(0);
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));

        let claim = |value: &ExecutionCondition| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(
                ExecutionCondition::predicate(symbol.into(), substitution, vec![value.clone().borrowed()]),
            )))
        };

        let owners = expressions.iter().enumerate().map(|(index, expression)| {
            let slot = storage.push_identity(StorageIdentity::Temporary(*expression)).expect("a produced owner has a slot");
            let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(*expression));
            let contents = ExecutionCondition::constructed(owner.clone(), [(field, owner.clone().project(field))].into());
            let value = if index == 0 { contents } else { ExecutionCondition::owned_value(owner, contents) };

            value.captured_value(StorageCapturedValue::new(StorageTarget::storage(StoragePath::root(slot)), Default::default()))
        }).collect::<Vec<_>>();

        for holds_on_backedge in [false, true] {
            let mut left = ExecutionState::default();
            let mut right = ExecutionState::default();

            for ((state, has_witness), owner) in [(&mut left, true), (&mut right, holds_on_backedge)].into_iter().zip(&owners) {
                state.assign(place.clone(), owner.clone());

                if has_witness {
                    let condition = claim(owner);

                    state.carry_guarantee(owner.clone(), condition.clone());
                    state.assume_contract_condition(condition);
                }
            }

            let header = crate::analysis::id::AnalysisBlockId::from_slot(unit_id, 3);

            super::join_states(&mut left, &right, super::ExecutionJoin::LoopHeader(header));

            let joined = left.current.live_value(&place).expect("both edges initialize the owner");

            assert_eq!(left.proof().prove_trusted(&claim(&joined)) == Some(true), holds_on_backedge);
        }
    }

    #[test]
    fn absent_slots_cannot_erase_a_transferred_values_owner_layout() {
        use super::super::super::current::{CurrentValue, ValueAvailability};
        use bray_symbols::{DependencyOwnedResult, DependencyOwnedTransfer, DependencyValuePreservation};

        let place = crate::ExecutionPlace::slot(1);
        let value = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(0)));

        let layout = DependencyOwnedResult::Transfer(DependencyOwnedTransfer::new(value.clone(), [])
            .with_preservation(DependencyValuePreservation::all()));

        for availability in [ValueAvailability::Absent, ValueAvailability::Present] {
            let mut left = ExecutionState::default();
            let mut right = ExecutionState::default();

            for state in [&mut left, &mut right] {
                state.owned_results.insert(value.clone(), layout.clone());
            }

            left.current.write(place.clone(), CurrentValue {
                value: ExecutionCondition::unknown(),
                availability: ValueAvailability::Absent,
            });

            right.current.write(place.clone(), CurrentValue { value: value.clone(), availability });

            let mut joined = Some(left);

            super::merge(&mut joined, &Some(right), super::ExecutionJoin::Boundary);
            assert_eq!(joined.expect("reachable join").owned_result(&value), layout);
        }
    }

    #[test]
    fn joining_postconditions_preserves_implicit_field_snapshots() {
        use bray_bound_tree::{BoundUnitId, StorageMutation, StorageProjection};
        use bray_symbols::SymbolOrdinal;
        use std::sync::Arc;

        let place = crate::ExecutionPlace::slot(2);
        let origin = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(0)));
        let marker = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let updated = StorageProjection::TupleElement(SymbolOrdinal::new(1));

        let (unit, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 3);

        let mutation = StorageMutation::Operation(sites[0].into());
        let loan = origin.clone().borrowed();

        let refreshed_owned = ExecutionCondition::owned_value(origin.clone(),
            ExecutionCondition::constructed(ExecutionCondition::post_state(mutation, origin.clone()),
                [(updated, ExecutionCondition::boolean(false))].into()));

        let refreshed = loan.with_referent(refreshed_owned.clone());

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");
        let substitution = crate::test_support::empty_substitution(predicate.into());

        let held = |value: ExecutionCondition| ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(
            ExecutionCondition::predicate(predicate.into(), substitution, vec![value.project(marker).borrowed()]),
        )));

        let boundary = super::ExecutionJoin::Block(crate::analysis::id::AnalysisBlockId::from_slot(BoundUnitId::new(0), 1));

        for valid in [false, true] {
            let mut left = ExecutionState::default();
            let mut right = ExecutionState::default();

            for (state, value, established) in [(&mut left, &loan, true), (&mut right, &refreshed, valid)] {
                state.assign(place.clone(), value.clone());

                if established {
                    let guarantee = held(value.clone());

                    state.carry_guarantee(value.clone(), guarantee.clone());
                    guarantee.assume(true, &mut state.trusted_assumptions);
                }
            }

            let mut joined = Some(left);
            let incoming = Some(right);

            super::merge(&mut joined, &incoming, boundary);

            let state = joined.as_ref().expect("reachable joined loan");
            let value = place.value_in(&state.current).expect("initialized joined reference");

            assert_eq!(held(value.clone()).prove_trusted(&state.trusted_assumptions, &state.assumptions) == Some(true), valid,
                "valid={valid}, value={value:?}, facts={:?}", state.trusted_assumptions);

            assert_eq!(value.owned_components().count(), 0, "a loan cannot acquire its pointee's ownership");
            assert!(!super::merge(&mut joined, &incoming, boundary), "the same predecessor must stabilize");
        }

        let second_owned = ExecutionCondition::owned_value(
            origin.clone(),
            ExecutionCondition::constructed(
                ExecutionCondition::post_state(StorageMutation::Operation(sites[1].into()), origin.clone()),
                [(updated, ExecutionCondition::boolean(true))].into(),
            ),
        );

        let second = loan.with_referent(second_owned.clone());

        let third_owned = ExecutionCondition::owned_value(
            origin.clone(),
            ExecutionCondition::constructed(
                ExecutionCondition::post_state(StorageMutation::Operation(sites[2].into()), origin),
                [(updated, ExecutionCondition::boolean(false))].into(),
            ),
        );

        let third = loan.with_referent(third_owned.clone());

        let mut storage = bray_bound_tree::StoragePlanBuilder::new(unit.unit(), unit.key().kind());

        let slot = storage.push_identity(bray_bound_tree::StorageIdentity::Temporary(sites[0]))
            .expect("owned join has a captured storage coordinate");

        let capture = bray_bound_tree::StorageCapturedValue::new(
            bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slot)),
            Default::default(),
        );

        let captured_first = refreshed_owned.clone().captured_value(capture.clone());
        let captured_second = second_owned.clone().captured_value(capture.clone());
        let captured_third = third_owned.clone().captured_value(capture);

        for (first, second) in [(&refreshed, &second), (&refreshed_owned, &second_owned), (&captured_first, &captured_second)] {
            for valid in [false, true] {
                let mut left = ExecutionState::default();
                let mut right = ExecutionState::default();

                for (state, value, established) in [(&mut left, first, true), (&mut right, second, valid)] {
                    state.assign(place.clone(), value.clone());

                    if established {
                        let guarantee = held(value.clone());

                        state.carry_guarantee(value.clone(), guarantee.clone());
                        guarantee.assume(true, &mut state.trusted_assumptions);
                    }
                }

                super::join_states(&mut left, &right, boundary);

                let joined = place.value_in(&left.current).expect("both edges retain the value");

                assert_eq!(left.proof().prove_trusted(&held(joined)) == Some(true), valid,
                    "a sibling change must neither lose nor invent the marker");
            }
        }

        let next_boundary = super::ExecutionJoin::Block(crate::analysis::id::AnalysisBlockId::from_slot(BoundUnitId::new(0), 2));

        for (first, second, third) in [
            (&refreshed, &second, &third),
            (&refreshed_owned, &second_owned, &third_owned),
            (&captured_first, &captured_second, &captured_third),
        ] {
            let mut left = ExecutionState::default();
            let mut right = ExecutionState::default();

            for (state, value) in [(&mut left, first), (&mut right, second)] {
                state.assign(place.clone(), value.clone());

                let guarantee = held(value.clone());

                state.carry_guarantee(value.clone(), guarantee.clone());
                guarantee.assume(true, &mut state.trusted_assumptions);
            }

            super::join_states(&mut left, &right, boundary);

            for valid in [false, true] {
                let mut candidate = left.clone();
                let mut incoming = ExecutionState::default();

                incoming.assign(place.clone(), third.clone());

                if valid {
                    let guarantee = held(third.clone());

                    incoming.carry_guarantee(third.clone(), guarantee.clone());
                    guarantee.assume(true, &mut incoming.trusted_assumptions);
                }

                super::join_states(&mut candidate, &incoming, next_boundary);

                let joined = place.value_in(&candidate.current).expect("repeated join retains the value");

                assert_eq!(candidate.proof().prove_trusted(&held(joined)) == Some(true), valid,
                    "a repeated join must preserve only the marker held by both predecessors");
            }
        }
    }

    #[test]
    fn ordinary_branch_constraints_compose_without_reviving_forgotten_paths() {
        use bray_bound_tree::BoundOperator;

        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));
        let first = input(0);
        let second = input(1);
        let rejected = ExecutionCondition::operation(BoundOperator::LogicalAnd, vec![first.clone(), second.clone()]);
        let mut skipped = ExecutionState::default();

        first.clone().assume(false, &mut skipped.assumptions);

        let mut evaluated = ExecutionState::default();

        first.assume(true, &mut evaluated.assumptions);
        second.assume(false, &mut evaluated.assumptions);

        let mut joined = Some(skipped);
        let incoming = Some(evaluated);

        assert!(super::merge(&mut joined, &incoming, super::ExecutionJoin::Boundary));
        assert!(!rejected.can_assume(true, &joined.as_ref().expect("reachable join").assumptions));
        assert!(!super::merge(&mut joined, &incoming, super::ExecutionJoin::Boundary));
        assert!(super::merge(&mut joined, &Some(ExecutionState::default()), super::ExecutionJoin::Boundary));
        assert!(rejected.can_assume(true, &joined.as_ref().expect("reachable join").assumptions));
        assert!(!super::merge(&mut joined, &incoming, super::ExecutionJoin::Boundary));
    }

    #[test]
    fn unchanged_scalar_observations_do_not_follow_an_overwritten_copy() {
        let input = |id| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(id)));
        let field = |id| bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(id));
        let scalar = ExecutionCondition::scalar_observation(input(1), input(2));
        let source = ExecutionCondition::constructed(input(0), [(field(0), scalar.clone()), (field(1), input(2))].into());
        let joined = ExecutionCondition::constructed(input(0), [(field(0), scalar.clone()), (field(1), input(3))].into());
        let mut values = BTreeMap::new();
        let mut identities = BTreeMap::new();

        super::result_replacements(&source, &joined, &Default::default(), &Default::default(), &mut values, &mut identities);

        assert_eq!(scalar.with_joined_values(&values, &identities), scalar,
            "an unchanged scalar context retains its original immutable copied value");

        assert_eq!(input(2).with_joined_values(&values, &identities), input(3),
            "the overwritten observation still moves to its new contents");
    }

    #[test]
    fn retired_snapshots_cannot_rename_live_loan_data() {
        let place = crate::ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(1)));
        let source = owner.clone().borrowed();
        let field = bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));

        let joined = source.with_referent(ExecutionCondition::constructed(owner,
            [(field, ExecutionCondition::boolean(false))].into()));

        for retired in [false, true] {
            let mut state = ExecutionState::default();

            state.current.insert(place.clone(), source.clone());
            if retired { state.current.retire(&place); }

            let mut values = BTreeMap::new();
            let mut identities = BTreeMap::new();

            current_replacements(&state, &[(place.clone(), joined.clone())].into(),
                &Default::default(), &Default::default(), &mut values, &mut identities);

            assert_eq!(values.is_empty(), retired, "only a live observation contributes a value replacement");
            assert!(identities.is_empty(), "loan contents cannot replace their physical identity");
            assert_eq!(state.current.get(&place), Some(&source), "terminal data remains available for contract checking");
        }
    }
    #[test]
    fn reference_data_join_preserves_unchanged_nested_data() {
        let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 1);

        let source = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0]));
        let field = bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));
        let marker = source.clone().project(field).project(field).project(field);

        let data = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(9)))
            .with_component(&[bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0)); 3], marker.clone());

        let joined = ExecutionCondition::owned_value(source.clone(), data);
        let mut values = BTreeMap::new();

        super::reached_data_replacements(&source, &joined, &Default::default(), &mut values,
            &mut { ExecutionCondition::WORK_LIMIT });

        assert_eq!(marker.with_joined_values(&values, &BTreeMap::new()), marker,
            "joining changed containers must not erase unchanged nested data");
    }

    #[test]
    fn bare_current_inputs_preserve_only_the_unchanged_nested_observation() {
        use bray_bound_tree::{BoundUnitId, StorageProjection};
        use bray_symbols::SymbolOrdinal;
        use crate::ExecutionPlace;

        let place = ExecutionPlace::slot(0);
        let root = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let nested = StorageProjection::TupleElement(SymbolOrdinal::new(1));
        let child = root.clone().project(field);
        let original = child.clone().project(nested);
        let join = crate::ExecutionJoinSite::Block(BoundUnitId::new(0), 1);
        let version = ExecutionCondition::new(crate::ExecutionConditionKind::Joined(join, place.clone()));

        for unchanged in [true, false] {
            let current = if unchanged { original.clone() } else { version.clone().project(field).project(nested) };

            let joined = ExecutionCondition::owned_value(root.clone(), ExecutionCondition::constructed(version.clone(), [
                (field, ExecutionCondition::owned_value(child.clone(), ExecutionCondition::constructed(
                    version.clone().project(field), [(nested, current)].into(),
                ))),
            ].into()));

            let mut state = ExecutionState::default();

            state.current.insert(place.clone(), root.clone());

            let mut values = BTreeMap::new();
            let mut identities = BTreeMap::new();

            current_replacements(&state, &[(place.clone(), joined)].into(),
                &Default::default(), &Default::default(), &mut values, &mut identities);

            assert_eq!(original.with_joined_values(&values, &identities) == original, unchanged,
                "unchanged={unchanged}");
        }
    }
}
