use std::collections::{BTreeMap, BTreeSet};

use bray_base::{Difference, PersistentMap};

use crate::execution_guarantees::{ExecutionCondition, ExecutionJoinSite, ExecutionSubstitution, common_components};

use super::super::super::super::id::AnalysisBlockId;
use super::super::super::state::ExecutionState;

use super::current::{JoinedCurrent, assume_availability, join_current, joined_current_owners, publish_joined_values};
use super::replacements::{
    common_join_conditions, current_replacements, forget_replaced_values, result_replacements, stable_observations,
};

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
    pub(in crate::analysis::guarantee::flow) fn retained_selector(self) -> Option<&'result ExecutionCondition> {
        match self {
            Self::Selection(selector)
                if !selector.contains_unknown() && !selector.contains_trusted() && !selector.observes_live(None) =>
            {
                Some(selector)
            }
            _ => None,
        }
    }

    pub(in crate::analysis) fn incoming_block(
        graph: &super::super::super::super::model::ControlFlowGraph,
        block: AnalysisBlockId,
    ) -> Self {
        if graph.is_loop_header(block) {
            Self::LoopHeader(block)
        } else {
            Self::Block(block)
        }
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

    /// The storage that a result join publishes its joined result into.
    pub(super) fn published(self) -> Option<&'result crate::ExecutionPlace> {
        match self {
            Self::Result { published, .. } => published,
            _ => None,
        }
    }

    /// The name of the joined result at a place inside the storage that the join publishes it into.
    pub(super) fn published_identity(self, place: &crate::ExecutionPlace) -> Option<ExecutionCondition> {
        let Self::Result { root, published: Some(published), .. } = self else {
            return None;
        };

        published.contains(place).then(|| {
            place.projections[published.projections.len()..]
                .iter()
                .copied()
                .fold(root.clone(), ExecutionCondition::project)
        })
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
            && expression == produced
        {
            return sources.map(Some);
        }

        states.map(|state| state.pending_results.get(&expression))
    }

    pub(super) fn observation_site(self) -> Option<ExecutionJoinSite> {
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

pub(in crate::analysis::guarantee::flow) fn join_states(
    target: &mut ExecutionState,
    incoming: &ExecutionState,
    join: ExecutionJoin,
) -> bool {
    let paths = target.join_paths;

    let block = match join {
        ExecutionJoin::Block(block) => Some(block),
        _ => None,
    };

    // A loop header names no path. Every other join names its alternatives.
    let names = (!matches!(join, ExecutionJoin::LoopHeader(_)))
        .then(|| super::super::joins::join_names(target, incoming.join_paths, block));

    let (incoming_joined, mut changed, claimed) = join_observations(target, incoming, join, names.clone());

    let incoming = &incoming_joined;

    changed |= target.completion_dependencies.union_with(&incoming.completion_dependencies);

    // Intersection reports changed retained evidence. It can also edit values in place without a report.
    let entries = target
        .entries
        .differences(&incoming.entries)
        .into_iter()
        .filter_map(|difference| match difference {
            Difference::Left(..) => None,
            Difference::Right(site, evidence) => Some((*site, evidence.clone(), true)),
            Difference::Both(site, previous, evidence) => {
                let mut intersected = previous.clone();
                let reported = std::sync::Arc::make_mut(&mut intersected).intersect(evidence, &target.proofs);

                (reported || intersected != *previous).then_some((*site, intersected, reported))
            }
        })
        .collect::<Vec<_>>();

    for (site, evidence, reported) in entries {
        changed |= reported;
        target.entries.insert(site, evidence);
    }

    let before = target.assumptions.clone();

    // The clauses of the target's alternatives that only witnesses prove stay, as its ordinary clauses do.
    let own_claims = names
        .as_ref()
        .map(|names| {
            target
                .trusted_assumptions
                .iter()
                .filter(|(condition, _)| condition.last_join_path() >= names.start)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    // Joining the same incoming state again takes new path names and reports a change. The
    // analysis still terminates because every cycle passes a loop header, which takes no new
    // name and restarts the numbers. The graph asserts that each cycle has one.
    //
    // A loop header widens incoming path history. The shared and independently
    // proved join facts above still describe the current iteration's values.
    //
    // A witness claim of this join or of the target's alternatives keeps the names.
    let clauses = names.clone().and_then(|names| {
        super::super::joins::path_clauses(target, incoming, names, claimed || !own_claims.is_empty())
    });

    let named = clauses.is_some();

    changed |= target.trust_boundaries.intersect_with(&incoming.trust_boundaries);

    target.assumptions.intersect_with(&incoming.assumptions);

    target.join_paths = target.join_paths.max(incoming.join_paths);
    target.open_join = None;

    if let Some(clauses) = clauses {
        let names = names.expect("only a join with names has clauses");

        target.join_paths = names.end - 1;
        target.open_join = block.map(|block| (block, names));

        for clause in clauses {
            clause.assume(true, &mut target.assumptions);
        }
    }

    changed |= before != target.assumptions;

    // Proven truth is intersected below; retain every possible carrier obligation.
    let witnesses = target
        .witnesses
        .differences(&incoming.witnesses)
        .into_iter()
        .filter_map(|difference| match difference {
            Difference::Left(..) => None,
            Difference::Right(carrier, witness) => Some((carrier.clone(), std::sync::Arc::clone(witness))),
            Difference::Both(carrier, previous, witness) => {
                let mut merged = std::sync::Arc::clone(previous);

                merged.merge(witness).then(|| (carrier.clone(), merged))
            }
        })
        .collect::<Vec<_>>();

    changed |= !witnesses.is_empty();
    target.witnesses.extend(witnesses);

    let before = target.trusted_assumptions.clone();

    target.trusted_assumptions.intersect_with(&incoming.trusted_assumptions);

    for (condition, holds) in own_claims.into_iter().filter(|_| named) {
        condition.assume(holds, &mut target.trusted_assumptions);
    }

    changed |= before != target.trusted_assumptions;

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

    // The joins inside a loop take the same numbers again on the next iteration. Each
    // iteration starts from the numbers before the loop, so no fact may name a later one.
    if let ExecutionJoin::LoopHeader(_) = join {
        let first = paths.min(incoming.join_paths);
        let latest = paths.max(incoming.join_paths);

        if first < latest {
            changed |= target.retire_join_paths(first);
        }
    }

    changed |= target.join_paths != paths;

    debug_assert!(
        (&target.assumptions)
            .into_iter()
            .chain(&target.trusted_assumptions)
            .all(|(condition, _)| condition.last_join_path() <= target.join_paths),
        "a joined state names a path after its latest join {}",
        target.join_paths
    );

    changed
}

/// Add to each predecessor's facts that every joined current value equals that predecessor's value on its path.
/// A predecessor that holds no value at a place, or at a component below it, says nothing about the joined value
/// there. Returns, for each predecessor, each place with facts and where its facts end.
fn current_path_facts<'a>(
    predecessors: [&ExecutionState; 2],
    joined_values: &'a BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
    unheld: &[BTreeSet<crate::ExecutionPlace>; 2],
    paths: &mut [Vec<ExecutionCondition>; 2],
    read: &mut [Option<std::collections::HashSet<ExecutionCondition>>; 2],
) -> [Vec<(usize, &'a crate::ExecutionPlace)>; 2] {
    let mut places = [Vec::new(), Vec::new()];

    for (place, joined) in joined_values {
        for ((((state, unheld), facts), read), places) in predecessors
            .into_iter()
            .zip(unheld)
            .zip(&mut *paths)
            .zip(&mut *read)
            .zip(&mut places)
        {
            if !unheld.contains(place)
                && let Some(source) = place.value_in(&state.current)
            {
                // The places below an owner sort right after it.
                let below = unheld
                    .range::<crate::ExecutionPlace, _>((std::ops::Bound::Excluded(place), std::ops::Bound::Unbounded))
                    .take_while(|other| other.root == place.root && other.projections.starts_with(&place.projections))
                    .map(|other| &other.projections[place.projections.len()..])
                    .collect::<Vec<_>>();

                super::super::joins::path_facts(
                    joined,
                    &source,
                    &state.ordinary_proof(),
                    &mut fact_reads(state, joined_values, read),
                    &below,
                    facts,
                );

                if facts.len() > places.last().map_or(0, |(end, _)| *end) {
                    places.push((facts.len(), place));
                }
            }
        }
    }

    places
}

/// Assume each predecessor's path facts. `places` names the place of each fact that ties a current value.
fn assume_path_facts(
    predecessors: [&mut ExecutionState; 2],
    paths: [Vec<ExecutionCondition>; 2],
    places: &[Vec<(usize, &crate::ExecutionPlace)>; 2],
) {
    for ((state, facts), places) in predecessors.into_iter().zip(paths).zip(places) {
        for (index, fact) in facts.into_iter().enumerate() {
            // A fact that its own predecessor refutes forces the join's path, so the other predecessor's facts
            // would hold unconditionally after the join. The fact relates the joined value to the predecessor's
            // value.
            debug_assert_ne!(
                state.ordinary_proof().decide(&fact),
                Some(false),
                "a predecessor refutes the path fact {fact:?} at {}",
                places
                    .iter()
                    .find(|(end, _)| index < *end)
                    .map_or_else(|| "a joined result".to_owned(), |(_, place)| format!("{place:?}"))
            );

            fact.assume(true, &mut state.assumptions);
        }
    }
}

/// Whether something can constrain the value after the join: a fact of the state reads it, or the joined
/// storage still holds it. The values are collected once per join.
fn fact_reads<'a>(
    state: &'a ExecutionState,
    joined: &'a BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
    read: &'a mut Option<std::collections::HashSet<ExecutionCondition>>,
) -> impl FnMut(&ExecutionCondition) -> bool + 'a {
    |value| {
        read.get_or_insert_with(|| {
            (&state.assumptions)
                .into_iter()
                .chain(&state.trusted_assumptions)
                .map(|(condition, _)| condition)
                .chain(joined.values())
                .flat_map(ExecutionCondition::observations)
                .cloned()
                .collect()
        })
        .contains(value)
    }
}

fn join_observations<'a>(
    target: &mut ExecutionState,
    incoming: &'a ExecutionState,
    join: ExecutionJoin,
    names: Option<std::ops::Range<u32>>,
) -> (std::borrow::Cow<'a, ExecutionState>, bool, bool) {
    let mut changed = false;
    let mut claimed = false;
    let mut incoming_joined = std::borrow::Cow::Borrowed(incoming);

    let mut left = BTreeMap::new();
    let mut right = BTreeMap::new();
    let mut left_identities = BTreeMap::new();
    let mut right_identities = BTreeMap::new();

    let changed_carrier_evidence = matches!(join, ExecutionJoin::Selection(_))
        && (!target.witnesses.is_empty() || !incoming.witnesses.is_empty())
        && (target.witnesses != incoming.witnesses || target.trusted_assumptions != incoming.trusted_assumptions);

    let mut joins = join.explicit_result().is_some() || changed_carrier_evidence;

    let mut results = Vec::new();
    let mut joined_facts = Vec::new();

    let published = join.published();
    let unknown = ExecutionCondition::unknown();

    let JoinedCurrent {
        values: joined_values,
        availability,
        availability_guards,
        availability_facts,
        collected_places,
        unheld,
        changed: current_changed,
    } = join_current(target, incoming, join, &mut joined_facts);

    joins |= current_changed;

    let mut paths = [Vec::new(), Vec::new()];
    let mut read = [None, None];

    // A loop header names no path, so path facts would tie nothing there. Its back edge also still reads the
    // header's names from the previous iteration, so a fact there would equate two iterations' values.
    let path_places = if names.is_some() {
        current_path_facts([&*target, incoming], &joined_values, &unheld, &mut paths, &mut read)
    } else {
        Default::default()
    };

    let pending_results = target
        .pending_results
        .keys()
        .chain(incoming.pending_results.keys())
        .copied()
        .filter(|expression| join.joins_private_result(*expression))
        .chain(join.explicit_result())
        .collect::<BTreeSet<_>>();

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

    let mut owned_results = joined_current_owners(target, incoming, join, &joined_values);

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
            let joined = joined_values
                .get(place)
                .expect("the published result has a joined storage value");

            results.push((expression, joined.clone()));
            continue;
        }

        let [value, other] = join
            .result_inputs(expression, [target, incoming])
            .map(|source| source.unwrap_or(&unknown));

        let root = match join {
            ExecutionJoin::Result { root, .. } => root.clone(),
            _ => ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)),
        };

        let joined = common_components(
            value,
            other,
            Some(root),
            (
                &target.proofs.ordinary_proof(&target.assumptions),
                &incoming.proofs.ordinary_proof(&incoming.assumptions),
            ),
            &mut joined_facts,
            &mut { ExecutionCondition::WORK_LIMIT },
        );

        joins |= value != &joined || other != &joined;

        for (((state, source), facts), read) in [(&*target, value), (incoming, other)]
            .into_iter()
            .zip(&mut paths)
            .zip(&mut read)
            .filter(|_| names.is_some())
        {
            super::super::joins::path_facts(
                &joined,
                source,
                &state.ordinary_proof(),
                &mut fact_reads(state, &joined_values, read),
                &[],
                facts,
            );
        }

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

        if join.explicit_result().is_some()
            || value != other
            || target.owned_results.get(value) != incoming.owned_results.get(other)
        {
            owned_results.insert(
                joined.clone(),
                super::super::witnesses::owned_alternatives((target, value), (incoming, other), &joined),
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
            (target, &left_substitution),
            (incoming, &right_substitution),
            &joined_values,
        ));

        let conditional = super::super::witnesses::conditional_facts(
            (target, &left_substitution),
            (incoming_joined.as_ref(), &right_substitution),
            super::super::snapshots::JoinedValues {
                current: &joined_values,
                results: results
                    .iter()
                    .filter(|_| published.is_none())
                    .map(|(expression, joined)| (join.result_inputs(*expression, [target, incoming]), joined)),
                collected: collected_places.as_ref(),
            },
            &availability_guards,
            names.clone(),
            &mut joined_facts,
        );

        target.join_values(&left_substitution, true);

        let incoming = incoming_joined.to_mut();

        // The joined storage is assembled separately. Only the incoming
        // predecessor's surviving evidence and evaluated values are read below.
        incoming.join_values(&right_substitution, false);

        claimed = names.is_some_and(|names| {
            joined_facts
                .iter()
                .map(|(condition, _)| condition)
                .chain(
                    conditional
                        .iter()
                        .flat_map(|witness| witness.clauses.iter().map(|(_, clause, _)| clause)),
                )
                .any(|condition| condition.last_join_path() >= names.start)
        });

        super::super::witnesses::retain_conditional_guarantees(target, incoming, &conditional);

        assume_path_facts([&mut *target, &mut *incoming], paths, &path_places);

        for (condition, holds) in joined_facts {
            condition.clone().assume(holds, &mut target.assumptions);
            condition.assume(holds, &mut incoming.assumptions);
        }

        changed |= publish_joined_values(target, incoming, joined_values, availability, results);
    }

    for (value, ownership) in owned_results {
        changed |= target.owned_results.insert(value, ownership);
    }

    (incoming_joined, changed, claimed)
}

/// Values that differ between predecessors become unknown, as do values only one predecessor has.
fn merge_values<K: Ord + Clone + std::hash::Hash>(
    target: &mut PersistentMap<K, ExecutionCondition>,
    incoming: &PersistentMap<K, ExecutionCondition>,
) -> bool {
    let unknown = target
        .differences(incoming)
        .into_iter()
        .filter_map(|difference| match difference {
            Difference::Left(key, value) | Difference::Both(key, value, _) => {
                (!value.is_unknown()).then(|| key.clone())
            }
            Difference::Right(key, _) => Some(key.clone()),
        })
        .collect::<Vec<_>>();

    let changed = !unknown.is_empty();

    target.extend(unknown.into_iter().map(|key| (key, ExecutionCondition::unknown())));

    changed
}

#[cfg(test)]
mod tests {
    use super::{ExecutionCondition, ExecutionState};

    #[test]
    fn copies_with_shared_contents_keep_their_own_evidence() {
        use bray_bound_tree::BoundUnitId;

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let [first, second] = [0, 1].map(crate::ExecutionPlace::slot);

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");
        let substitution = crate::test_support::empty_substitution(predicate.into());

        let claim = |value: &ExecutionCondition| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(
                ExecutionCondition::predicate(predicate.into(), substitution, vec![value.clone().borrowed()]),
            )))
        };

        let [mut left, right] = [2, 3].map(|contents| {
            let mut state = ExecutionState::default();

            for (place, owner) in [(&first, 4), (&second, 5)] {
                state.assign(
                    place.clone(),
                    ExecutionCondition::scalar_observation(input(owner), input(contents)),
                );
            }

            let value = state.current.live_value(&first).expect("the first copy is initialized");

            state.carry_guarantee(value.clone(), claim(&value));
            state.assume_contract_condition(claim(&value));

            state
        });

        let block = super::AnalysisBlockId::from_slot(BoundUnitId::new(0), 1);

        super::join_states(&mut left, &right, super::ExecutionJoin::Block(block));

        let [first, second] =
            [first, second].map(|place| left.current.live_value(&place).expect("both paths initialize the copies"));

        assert_eq!(first.computed_value(), second.computed_value());
        assert_ne!(first.owner_identity(), second.owner_identity());
        assert_eq!(left.proof().decide(&claim(&first)), Some(true));
        assert_ne!(left.proof().decide(&claim(&second)), Some(true));
    }

    #[test]
    fn copies_do_not_share_a_name_that_already_exists() {
        use super::super::current::joined_observation;
        use super::{AnalysisBlockId, ExecutionJoin};
        use crate::ExecutionPlace;

        let block = ExecutionJoin::Block(AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1));

        let [retired, copy, other] = [0, 1, 2].map(ExecutionPlace::slot);

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        // An earlier iteration of this join created the name.
        let existing = joined_observation(block.observation_site().expect("a block names its joins"), &retired);

        let predecessor = |contents: [&ExecutionCondition; 3]| {
            let mut state = ExecutionState::default();

            for ((place, owner), contents) in [(&retired, 3), (&copy, 4), (&other, 5)].into_iter().zip(contents) {
                state.assign(
                    place.clone(),
                    ExecutionCondition::scalar_observation(input(owner), contents.clone()),
                );
            }

            state
        };

        let mut left = predecessor([&input(6), &input(6), &existing]);
        let right = predecessor([&existing; 3]);

        left.current.retire(&retired);

        super::join_states(&mut left, &right, block);

        let [copy, other] =
            [copy, other].map(|place| left.current.live_value(&place).expect("both paths initialize the copies"));

        assert_ne!(copy.computed_value(), other.computed_value());
    }

    #[test]
    fn a_join_reports_changed_current_storage_before_it_stabilizes() {
        use crate::ExecutionConditionKind::Input;
        use crate::ExecutionPlace;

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

        let literal = |kind| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
                bray_symbols::ConstantValueData::new(crate::test_support::error_type(), kind),
            )))
        };

        let integer = |value| literal(ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(value)));

        let below = |value: ExecutionCondition| {
            ExecutionCondition::operation(bray_bound_tree::BoundOperator::Less, vec![value, integer(2)])
        };

        let owner =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let header = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);
        let element = StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));

        // The entry leaves the slot empty, or stores a value without a payload.
        let cases = [
            (None, None),
            (None, Some(element)),
            (
                Some(literal(ConstantValueKind::NullableAbsent)),
                Some(StorageProjection::NullableValue),
            ),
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

                let before = joined
                    .current
                    .live_value(&value)
                    .expect("the value is initialized")
                    .computed_value()
                    .clone();

                next.assign(value.clone(), ExecutionCondition::scalar_observation(owner(4), integer(number)));

                if number == 7 {
                    let condition = |owner| {
                        if observed {
                            ExecutionCondition::scalar_observation(owner, below(before))
                        } else {
                            below(before)
                        }
                    };

                    next.assign(
                        stored.clone(),
                        match field {
                            None => condition(owner(5)),
                            Some(StorageProjection::NullableValue) => {
                                ExecutionCondition::new(crate::ExecutionConditionKind::Present(std::sync::Arc::new(
                                    condition(owner(5).project(StorageProjection::NullableValue)),
                                )))
                            }
                            Some(field) => ExecutionCondition::constructed(
                                owner(5),
                                [(field, condition(owner(5).project(field)))].into(),
                            ),
                        },
                    );
                }

                super::join_states(&mut joined, &next, super::ExecutionJoin::LoopHeader(header));
            }

            let current = joined
                .current
                .live_value(&value)
                .expect("the value is initialized")
                .computed_value()
                .clone();

            let kept = stored.value_in(&joined.current).expect("the loop stored a condition");
            let kept = field.map_or(kept.clone(), |field| kept.project(field));

            let kept = kept.nullable_payload_snapshot().unwrap_or(&kept).computed_value();

            assert!(!kept.is_unknown() && kept != &below(current), "{field:?}: {kept:?}");
        }
    }

    #[test]
    fn joined_owner_witnesses_observe_the_value_published_with_captures() {
        use bray_bound_tree::{
            BoundUnitId, StorageCapturedValue, StorageIdentity, StoragePath, StoragePlanBuilder, StorageProjection,
            StorageTarget,
        };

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

        let owners = expressions
            .iter()
            .enumerate()
            .map(|(index, expression)| {
                let slot = storage
                    .push_identity(StorageIdentity::Temporary(*expression))
                    .expect("a produced owner has a slot");

                let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(*expression));

                let contents =
                    ExecutionCondition::constructed(owner.clone(), [(field, owner.clone().project(field))].into());

                let value = if index == 0 {
                    contents
                } else {
                    ExecutionCondition::owned_value(owner, contents)
                };

                value.captured_value(StorageCapturedValue::new(
                    StorageTarget::storage(StoragePath::root(slot)),
                    Default::default(),
                ))
            })
            .collect::<Vec<_>>();

        for holds_on_backedge in [false, true] {
            let mut left = ExecutionState::default();
            let mut right = ExecutionState::default();

            for ((state, has_witness), owner) in
                [(&mut left, true), (&mut right, holds_on_backedge)].into_iter().zip(&owners)
            {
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

            assert_eq!(left.proof().decide(&claim(&joined)) == Some(true), holds_on_backedge);
        }
    }

    #[test]
    fn absent_slots_cannot_erase_a_transferred_values_owner_layout() {
        use super::super::super::super::current::{CurrentValue, ValueAvailability};
        use bray_symbols::{DependencyOwnedResult, DependencyOwnedTransfer, DependencyValuePreservation};

        let place = crate::ExecutionPlace::slot(1);
        let value = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(0)));

        let layout = DependencyOwnedResult::Transfer(
            DependencyOwnedTransfer::new(value.clone(), []).with_preservation(DependencyValuePreservation::all()),
        );

        for availability in [ValueAvailability::Absent, ValueAvailability::Present] {
            let mut left = ExecutionState::default();
            let mut right = ExecutionState::default();

            for state in [&mut left, &mut right] {
                state.owned_results.insert(value.clone(), layout.clone());
            }

            left.current.write(
                place.clone(),
                CurrentValue {
                    value: ExecutionCondition::unknown(),
                    availability: ValueAvailability::Absent,
                },
            );

            right
                .current
                .write(place.clone(), CurrentValue { value: value.clone(), availability });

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

        let refreshed_owned = ExecutionCondition::owned_value(
            origin.clone(),
            ExecutionCondition::constructed(
                ExecutionCondition::post_state(mutation, origin.clone()),
                [(updated, ExecutionCondition::boolean(false))].into(),
            ),
        );

        let refreshed = loan.with_referent(refreshed_owned.clone());

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");
        let substitution = crate::test_support::empty_substitution(predicate.into());

        let held = |value: ExecutionCondition| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::predicate(
                predicate.into(),
                substitution,
                vec![value.project(marker).borrowed()],
            ))))
        };

        let boundary =
            super::ExecutionJoin::Block(crate::analysis::id::AnalysisBlockId::from_slot(BoundUnitId::new(0), 1));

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

            assert_eq!(
                held(value.clone()).prove_trusted(&state.trusted_assumptions, &state.assumptions) == Some(true),
                valid,
                "valid={valid}, value={value:?}, facts={:?}",
                state.trusted_assumptions
            );

            assert_eq!(
                value.owned_components().count(),
                0,
                "a loan cannot acquire its pointee's ownership"
            );

            // Joining the same predecessor again names a new path, but proves the same claim.
            super::merge(&mut joined, &incoming, boundary);

            let state = joined.as_ref().expect("reachable joined loan");
            let value = place.value_in(&state.current).expect("initialized joined reference");

            assert_eq!(
                held(value).prove_trusted(&state.trusted_assumptions, &state.assumptions) == Some(true),
                valid,
                "the same predecessor keeps the joined claim"
            );

            // A loop header numbers its paths again, so the same predecessor changes nothing there.
            let header = super::ExecutionJoin::LoopHeader(crate::analysis::id::AnalysisBlockId::from_slot(
                BoundUnitId::new(0),
                1,
            ));

            super::merge(&mut joined, &incoming, header);

            assert!(
                !super::merge(&mut joined, &incoming, header),
                "joining the same predecessor at a loop header stabilizes"
            );

            let state = joined.as_ref().expect("reachable joined loan");
            let value = place.value_in(&state.current).expect("initialized joined reference");

            assert_eq!(
                held(value).prove_trusted(&state.trusted_assumptions, &state.assumptions) == Some(true),
                valid,
                "the loop header keeps the joined claim"
            );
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

        let slot = storage
            .push_identity(bray_bound_tree::StorageIdentity::Temporary(sites[0]))
            .expect("owned join has a captured storage coordinate");

        let capture = bray_bound_tree::StorageCapturedValue::new(
            bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slot)),
            Default::default(),
        );

        let captured_first = refreshed_owned.clone().captured_value(capture.clone());
        let captured_second = second_owned.clone().captured_value(capture.clone());
        let captured_third = third_owned.clone().captured_value(capture);

        for (first, second) in [
            (&refreshed, &second),
            (&refreshed_owned, &second_owned),
            (&captured_first, &captured_second),
        ] {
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

                assert_eq!(
                    left.proof().decide(&held(joined)) == Some(true),
                    valid,
                    "a sibling change must neither lose nor invent the marker"
                );
            }
        }

        let next_boundary =
            super::ExecutionJoin::Block(crate::analysis::id::AnalysisBlockId::from_slot(BoundUnitId::new(0), 2));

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

                assert_eq!(
                    candidate.proof().decide(&held(joined)) == Some(true),
                    valid,
                    "a repeated join must preserve only the marker held by both predecessors"
                );
            }
        }
    }

    #[test]
    fn ordinary_branch_constraints_compose_without_reviving_forgotten_paths() {
        use bray_bound_tree::BoundOperator;

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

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

        assert_eq!(
            joined.as_ref().expect("reachable join").ordinary_proof().decide(&rejected),
            Some(false)
        );

        // Joining a path that already reached the join again names it once more and proves the same.
        super::merge(&mut joined, &incoming, super::ExecutionJoin::Boundary);

        assert_eq!(
            joined.as_ref().expect("reachable join").ordinary_proof().decide(&rejected),
            Some(false)
        );

        assert!(super::merge(
            &mut joined,
            &Some(ExecutionState::default()),
            super::ExecutionJoin::Boundary
        ));

        assert_eq!(
            joined.as_ref().expect("reachable join").ordinary_proof().decide(&rejected),
            None
        );

        super::merge(&mut joined, &incoming, super::ExecutionJoin::Boundary);

        assert_eq!(
            joined.as_ref().expect("reachable join").ordinary_proof().decide(&rejected),
            None
        );
    }

    #[test]
    fn each_folded_predecessor_gets_its_own_path_name() {
        use bray_bound_tree::BoundOperator;

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let [x, y, z] = [0, 1, 2].map(input);

        let predecessor = |facts: &[(&ExecutionCondition, bool)]| {
            let mut state = ExecutionState::default();

            for (condition, holds) in facts {
                (*condition).clone().assume(*holds, &mut state.assumptions);
            }

            Some(state)
        };

        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);
        let mut joined = predecessor(&[(&x, true)]);

        for incoming in [
            predecessor(&[(&x, false), (&y, true)]),
            predecessor(&[(&x, false), (&y, false), (&z, true)]),
        ] {
            super::merge(&mut joined, &incoming, super::ExecutionJoin::Block(block));
        }

        let joined = joined.expect("reachable join");
        let proof = joined.ordinary_proof();
        let any = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![x.clone(), y.clone(), z.clone()]);

        // The three predecessors of one block are three alternatives of one join, each with its own name.
        assert_eq!(joined.join_paths, 3);
        assert_eq!(proof.decide(&any), Some(true));

        for fact in [&x, &y, &z] {
            assert_eq!(proof.decide(fact), None);
        }
    }

    #[test]
    fn a_later_alternative_with_the_same_path_names_moves_the_earlier_names() {
        use bray_bound_tree::BoundOperator;

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let [p, q, r, s, u, v] = [0, 1, 2, 3, 4, 5].map(input);

        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);

        let fold = |alternatives: [&[(&ExecutionCondition, bool)]; 2]| {
            let mut joined = None;

            for facts in alternatives {
                let mut state = ExecutionState::default();

                for (condition, holds) in facts {
                    (*condition).clone().assume(*holds, &mut state.assumptions);
                }

                super::merge(&mut joined, &Some(state), super::ExecutionJoin::Block(block));
            }

            joined.expect("reachable join")
        };

        // Both merges name their alternatives 1 and 2.
        let mut joined = fold([&[(&p, true), (&q, true)], &[(&p, false), (&r, true)]]);
        let incoming = fold([&[(&s, true), (&u, true)], &[(&s, false), (&v, true)]]);
        let own = joined.assumptions.clone();

        assert_eq!(joined.open_join, Some((block, 1..3)));
        assert_eq!(incoming.open_join, Some((block, 1..3)));

        super::join_states(&mut joined, &incoming, super::ExecutionJoin::Block(block));

        assert_eq!(joined.join_paths, 5);
        assert_eq!(joined.open_join, Some((block, 3..6)));

        let or = |a: &ExecutionCondition, b: &ExecutionCondition| {
            ExecutionCondition::operation(BoundOperator::LogicalOr, vec![a.clone(), b.clone()])
        };

        let path = |path| ExecutionCondition::new(crate::ExecutionConditionKind::JoinPath(path));

        // The earlier alternatives keep their own clauses under the names 3 and 4. Only the clause
        // that one of them holds gives way to one that covers the new alternative too.
        let mut stale = std::collections::BTreeSet::new();
        let mut shifted = std::collections::BTreeSet::new();

        or(&path(1), &path(2)).assume(true, &mut stale);

        for (condition, holds) in own.iter().filter(|fact| fact.0.last_join_path() > 0 && !stale.contains(*fact)) {
            condition.shift_join_paths(1, 2).assume(*holds, &mut shifted);
        }

        assert!(!shifted.is_empty());
        assert!(shifted.iter().all(|fact| joined.assumptions.contains(fact)));

        let decide = |assumed: &[&ExecutionCondition], goal: ExecutionCondition| {
            let mut state = joined.clone();

            for condition in assumed {
                (*condition).clone().assume(true, &mut state.assumptions);
            }

            state.ordinary_proof().decide(&goal)
        };

        // `p` rules out the second earlier alternative and `s` the second later one. One of the first two remains.
        assert_eq!(decide(&[&p, &s], or(&q, &u)), Some(true));
        assert_eq!(decide(&[&p, &s], q.clone()), None);
        assert_eq!(decide(&[&p, &s], u.clone()), None);
        assert_eq!(decide(&[&p, &s], or(&q, &v)), None);
        assert_eq!(decide(&[&p, &s], or(&r, &u)), None);
    }

    #[test]
    fn a_witness_claim_of_one_alternative_names_the_paths() {
        use bray_bound_tree::BoundOperator;

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let [carrier, place] = [0, 1].map(crate::ExecutionPlace::slot);

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");
        let substitution = crate::test_support::empty_substitution(predicate.into());

        let claim = |value: &ExecutionCondition| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(
                ExecutionCondition::predicate(predicate.into(), substitution, vec![value.clone().borrowed()]),
            )))
        };

        // Every alternative holds the same carrier, but only one carries the claim. The others alone hold a value at
        // `place` that a later condition can test. No ordinary fact of the claimed one tells it apart.
        let alternative = |claimed: bool| {
            let mut state = ExecutionState::default();

            state.assign(carrier.clone(), ExecutionCondition::scalar_observation(input(2), input(3)));

            let contents = if claimed {
                input(6).borrowed()
            } else {
                input(5)
            };

            state.assign(place.clone(), ExecutionCondition::scalar_observation(input(4), contents));

            if claimed {
                let value = state.current.live_value(&carrier).expect("the carrier is initialized");

                state.carry_guarantee(value.clone(), claim(&value));
                state.assume_contract_condition(claim(&value));
            }

            state
        };

        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);

        // The claimed alternative joins first or last.
        for (count, claimed_at) in [(2, 0), (2, 1), (3, 0), (3, 2)] {
            let mut joined = None;

            for index in 0..count {
                super::merge(
                    &mut joined,
                    &Some(alternative(index == claimed_at)),
                    super::ExecutionJoin::Block(block),
                );
            }

            let joined = joined.expect("reachable join");

            let value = joined
                .current
                .live_value(&carrier)
                .expect("every alternative initializes the carrier");

            let tested = joined
                .current
                .live_value(&place)
                .expect("every alternative initializes the place");

            let any = ExecutionCondition::operation(
                BoundOperator::LogicalOr,
                (1..=joined.join_paths)
                    .map(|path| ExecutionCondition::new(crate::ExecutionConditionKind::JoinPath(path)))
                    .collect(),
            );

            // The claim keeps the names, and one of them holds. The claim itself doesn't hold where another
            // alternative was taken.
            assert!(joined.join_paths >= 2, "{count} {claimed_at}");
            assert_eq!(joined.ordinary_proof().decide(&any), Some(true), "{count} {claimed_at}");
            assert_ne!(joined.proof().decide(&claim(&value)), Some(true), "{count} {claimed_at}");

            // A later condition that rules out the other alternatives leaves the claimed one.
            let mut ruled_out = joined.clone();

            ExecutionCondition::value_alias(tested.computed_value().clone(), input(5))
                .assume(false, &mut ruled_out.assumptions);

            assert_eq!(ruled_out.proof().decide(&claim(&value)), Some(true), "{count} {claimed_at}");
        }
    }

    #[test]
    fn moving_the_earlier_names_moves_their_witness_claims() {
        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let integer = |value| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
                bray_symbols::ConstantValueData::new(
                    crate::test_support::error_type(),
                    bray_symbols::ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(value)),
                ),
            )))
        };

        let [carrier, place] = [0, 1].map(crate::ExecutionPlace::slot);

        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidRead");
        let substitution = crate::test_support::empty_substitution(predicate.into());

        let claim = |value: &ExecutionCondition| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(
                ExecutionCondition::predicate(predicate.into(), substitution, vec![value.clone().borrowed()]),
            )))
        };

        // Every alternative holds the same carrier, but only one carries the claim. Each holds its own number at
        // `place`.
        let alternative = |number: u64, claimed: bool| {
            let mut state = ExecutionState::default();

            state.assign(carrier.clone(), ExecutionCondition::scalar_observation(input(1), input(2)));

            state.assign(place.clone(), ExecutionCondition::scalar_observation(input(3), integer(number)));

            if claimed {
                let value = state.current.live_value(&carrier).expect("the carrier is initialized");

                state.carry_guarantee(value.clone(), claim(&value));
                state.assume_contract_condition(claim(&value));
            }

            state
        };

        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);
        let inner = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 2);

        // The claimed alternative and one other build the open join with the names 1 and 2.
        let mut joined = Some(alternative(2, true));

        super::merge(&mut joined, &Some(alternative(3, false)), super::ExecutionJoin::Block(block));

        // The last alternative comes from a join of its own, which also names 1 and 2.
        let mut last = Some(alternative(4, false));

        super::merge(&mut last, &Some(alternative(5, false)), super::ExecutionJoin::Block(inner));
        super::merge(&mut joined, &last, super::ExecutionJoin::Block(block));

        let joined = joined.expect("reachable join");

        let value = joined
            .current
            .live_value(&carrier)
            .expect("every alternative initializes the carrier");

        let number = joined
            .current
            .live_value(&place)
            .expect("every alternative initializes the place");

        // The name 1 now belongs to the last alternative's own join, so the claim doesn't hold under it.
        let mut first = joined.clone();

        ExecutionCondition::new(crate::ExecutionConditionKind::JoinPath(1)).assume(true, &mut first.assumptions);

        assert_eq!(joined.join_paths, 5);
        assert_ne!(first.proof().decide(&claim(&value)), Some(true));

        // The claimed alternative is the only one that holds 2.
        let mut claimed = joined.clone();

        ExecutionCondition::value_alias(number.computed_value().clone(), integer(2))
            .assume(true, &mut claimed.assumptions);

        assert_eq!(claimed.proof().decide(&claim(&value)), Some(true));
    }

    #[test]
    fn an_absent_nullable_ties_no_payload_to_its_path() {
        use bray_bound_tree::StorageProjection;
        use bray_symbols::ConstantValueKind;

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let literal = |kind| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
                bray_symbols::ConstantValueData::new(crate::test_support::error_type(), kind),
            )))
        };

        let integer = |value| literal(ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(value)));

        let selector = input(0);
        let place = crate::ExecutionPlace::slot(1);
        let field = StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(0));

        let nullable = |count| {
            let payload = ExecutionCondition::constructed(
                input(3),
                [(field, ExecutionCondition::scalar_observation(input(4), integer(count)))].into(),
            );

            ExecutionCondition::constructed(input(2), [(StorageProjection::NullableValue, payload)].into())
        };

        // The first path proved the nullable absent, but its last payload is still recorded. The joined payload
        // is the second path's, which says nothing about the first path.
        let mut absent = ExecutionState::default();

        selector.clone().assume(true, &mut absent.assumptions);
        absent.assign(place.clone(), nullable(2));

        ExecutionCondition::operation(
            bray_bound_tree::BoundOperator::Equal,
            vec![input(2), literal(ConstantValueKind::NullableAbsent)],
        )
        .assume(true, &mut absent.assumptions);

        let mut present = ExecutionState::default();

        selector.clone().assume(false, &mut present.assumptions);
        present.assign(place.clone(), nullable(0));

        let mut joined = Some(absent);
        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);

        super::merge(&mut joined, &Some(present), super::ExecutionJoin::Block(block));

        assert_eq!(
            joined.expect("reachable join").ordinary_proof().decide(&selector),
            None,
            "the join keeps both paths"
        );
    }

    #[test]
    fn a_loop_header_ties_no_fact_that_its_back_edge_refutes() {
        use bray_symbols::ConstantValueKind;

        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let integer = |value| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
                bray_symbols::ConstantValueData::new(
                    crate::test_support::error_type(),
                    ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(value)),
                ),
            )))
        };

        let place = crate::ExecutionPlace::slot(0);

        let header = super::ExecutionJoin::LoopHeader(super::AnalysisBlockId::from_slot(
            bray_bound_tree::BoundUnitId::new(0),
            1,
        ));

        let mut entry = ExecutionState::default();

        entry.assign(place.clone(), ExecutionCondition::scalar_observation(input(1), integer(0)));

        // The back edge reads the header's counter and adds one.
        let advance = |state: &ExecutionState| {
            let mut back = state.clone();
            let counter = state.current.live_value(&place).expect("the counter is initialized");

            back.assign(
                place.clone(),
                ExecutionCondition::scalar_observation(
                    input(1),
                    ExecutionCondition::operation(
                        bray_bound_tree::BoundOperator::Add,
                        vec![counter.computed_value().clone(), integer(1)],
                    ),
                ),
            );

            back
        };

        let mut first = entry.clone();

        super::join_states(&mut first, &advance(&entry), header);

        // From the second iteration on, the back edge's counter is the header's joined counter plus one. A fact
        // that the joined counter equals it would refute the back edge.
        let back = advance(&first);

        let (joined, ..) = super::join_observations(&mut entry.clone(), &back, header, None);

        let proof = back.ordinary_proof();

        for (fact, holds) in joined.assumptions.iter() {
            assert_ne!(proof.decide(fact), Some(!holds), "the back edge refutes {fact:?}");
        }
    }

    #[test]
    fn a_released_slot_ties_no_value_to_its_path() {
        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let integer = |value: i64| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
                bray_symbols::ConstantValueData::new(
                    crate::test_support::error_type(),
                    bray_symbols::ConstantValueKind::Integer(crate::constant::from_big_integer(
                        num_bigint::BigInt::from(value),
                    )),
                ),
            )))
        };

        let selector = input(0);
        let place = crate::ExecutionPlace::slot(1);

        let predecessor = |selected: bool, contents: i64| {
            let mut state = ExecutionState::default();

            selector.clone().assume(selected, &mut state.assumptions);

            state.assign(
                place.clone(),
                ExecutionCondition::scalar_observation(input(2), integer(contents)),
            );

            state
        };

        // The first path released the slot, but its last value is still recorded there. The joined slot holds the
        // second path's value, which says nothing about the first path.
        let mut released = predecessor(true, 2);

        released.current.retire(&place);

        let mut joined = Some(released);
        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);

        super::merge(&mut joined, &Some(predecessor(false, 0)), super::ExecutionJoin::Block(block));

        assert_eq!(
            joined.expect("reachable join").ordinary_proof().decide(&selector),
            None,
            "the join keeps both paths"
        );
    }

    #[test]
    fn a_moved_component_ties_no_value_to_its_owners_path() {
        let input =
            |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(ordinal)));

        let integer = |value: i64| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::new(
                bray_symbols::ConstantValueData::new(
                    crate::test_support::error_type(),
                    bray_symbols::ConstantValueKind::Integer(crate::constant::from_big_integer(
                        num_bigint::BigInt::from(value),
                    )),
                ),
            )))
        };

        let selector = input(0);
        let owner = crate::ExecutionPlace::slot(1);

        let component = owner.clone().component(bray_bound_tree::StorageProjection::TupleElement(
            bray_symbols::SymbolOrdinal::new(0),
        ));

        // Each path moved the component out of the owner, which still records its last value. The joined
        // component holds one path's value, which says nothing about the other path.
        let predecessor = |selected: bool, contents: i64| {
            let mut state = ExecutionState::default();

            selector.clone().assume(selected, &mut state.assumptions);

            state.assign(
                component.clone(),
                ExecutionCondition::scalar_observation(input(2), integer(contents)),
            );

            state.current.retire(&component);

            state
        };

        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);

        for (first, second) in [(1, 0), (0, 1)] {
            let mut joined = Some(predecessor(true, first));

            super::merge(
                &mut joined,
                &Some(predecessor(false, second)),
                super::ExecutionJoin::Block(block),
            );

            let joined = joined.expect("reachable join");

            assert_eq!(joined.ordinary_proof().decide(&selector), None, "the join keeps both paths");
        }
    }

    #[test]
    fn loop_headers_number_paths_again_from_the_loop_entry() {
        let input = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::slot(0)));
        let block = super::AnalysisBlockId::from_slot(bray_bound_tree::BoundUnitId::new(0), 1);
        let mut entry = ExecutionState::default();
        let mut body = ExecutionState::default();

        input.clone().assume(true, &mut entry.assumptions);
        input.assume(false, &mut body.assumptions);

        let mut back = entry.clone();

        assert!(super::join_states(&mut back, &body, super::ExecutionJoin::Block(block)));
        assert_eq!(back.join_paths, 2);

        // The fold order of the entry and the back edge doesn't matter.
        for (mut header, incoming) in [(entry.clone(), &back), (back.clone(), &entry)] {
            assert!(super::join_states(
                &mut header,
                incoming,
                super::ExecutionJoin::LoopHeader(block)
            ));

            assert_eq!(header.join_paths, 0);
            assert!(header.assumptions.iter().all(|(condition, _)| condition.last_join_path() == 0));
        }
    }
}
