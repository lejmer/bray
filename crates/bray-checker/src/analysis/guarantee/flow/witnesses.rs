use crate::execution_guarantees::ExecutionAssumptions;
use crate::execution_guarantees::ExecutionProof;
use crate::execution_guarantees::{ExecutionSubstitution, SnapshotSubstitution};
use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::BoundOperator;

use super::super::state::ExecutionState;
use super::snapshots::{JoinedValues, join_snapshots};
use crate::ExecutionCondition;

/// Clauses retain one joined owner and its predecessor availability.
#[derive(Debug)]
pub(super) struct JoinedWitness {
    pub(super) owner: ExecutionCondition,
    pub(super) available: bool,
    pub(super) clauses: Vec<(ExecutionCondition, ExecutionCondition, bool)>,
}

/// Propose value-contract facts and prove each against both original predecessors. A fact that only one
/// predecessor proves holds under the path names of that predecessor's alternatives.
pub(super) fn conditional_facts<'value>(
    left: (&ExecutionState, &ExecutionSubstitution<'_>),
    right: (&ExecutionState, &ExecutionSubstitution<'_>),
    joined_values: JoinedValues<
        'value,
        impl IntoIterator<Item = ([Option<&'value ExecutionCondition>; 2], &'value ExecutionCondition)>,
    >,
    availability: &BTreeSet<(ExecutionCondition, ExecutionCondition)>,
    names: Option<std::ops::Range<u32>>,
    facts: &mut Vec<(ExecutionCondition, bool)>,
) -> Vec<JoinedWitness> {
    let mut guards = availability.clone();
    let inputs = join_snapshots([left.0, right.0], joined_values, &mut guards);

    let proposals = inputs.each_ref().map(joined_snapshot_proposals);
    let no_owners = BTreeMap::new();

    let [left_proposals, right_proposals] = proposals
        .each_ref()
        .map(|values| ExecutionSubstitution::new(values, &no_owners));

    let [left_inputs, right_inputs] = inputs.each_ref().map(SnapshotSubstitution::new);

    // Each predecessor's clauses hold unless none of its names holds. The last name is the right predecessor's.
    // A loop header names no path.
    let sides = names.map(|names| {
        [names.start..names.end - 1, names.end - 1..names.end]
            .map(|names| ExecutionCondition::operation(BoundOperator::LogicalNot, vec![super::joins::any_path(names)]))
    });

    let ordinary_proofs = [left.0, right.0].map(|state| state.ordinary_proof());

    let all_guards = guards.iter().map(|(_, guard)| guard).collect::<BTreeSet<_>>();

    let inactive = inactive_guards(
        all_guards.iter().copied(),
        [&left_inputs, &right_inputs],
        &ordinary_proofs,
        facts,
    );

    conditional_aliases(
        [left, right],
        [&left_inputs, &right_inputs],
        (&all_guards, sides.as_ref()),
        &inactive,
        &ordinary_proofs,
        facts,
    );

    if left.0.witnesses.is_empty() && right.0.witnesses.is_empty() {
        return Vec::new();
    }

    let candidates = witness_candidates([(left, &left_proposals), (right, &right_proposals)]);

    let mut retained = Vec::new();

    let source_proofs = [left.0, right.0].map(|state| state.proof());

    for (owner, (conditions, sources)) in candidates {
        if owner == ExecutionCondition::unknown() {
            continue;
        }

        // Each complete carrier supplies its own authority. An ordinary inactive
        // variant needs no trusted evidence, but another carrier cannot lend it.
        let predecessors = [(0, left.0, &left_inputs), (1, right.0, &right_inputs)].map(|(index, state, inputs)| {
            let (evidence, owning, available) =
                predecessor_evidence(state, (inputs.apply(&owner), &sources[index]), &source_proofs[index]);

            (state, inputs, evidence, owning, available)
        });

        let proofs = predecessors
            .each_ref()
            .map(|(state, _, evidence, _, _)| state.proofs.proof(evidence, &state.assumptions));

        let owning_proofs = predecessors
            .each_ref()
            .map(|(state, _, _, evidence, _)| state.proofs.proof(evidence, &state.assumptions));

        let proved = |clause: &ExecutionCondition| {
            predecessors
                .iter()
                .zip(&proofs)
                .all(|((_, inputs, _, _, _), proof)| proof.decide(&inputs.apply(clause)) == Some(true))
        };

        let owned = |clause: &ExecutionCondition| {
            predecessors
                .iter()
                .zip(&owning_proofs)
                .all(|((_, inputs, _, _, _), proof)| proof.decide(&inputs.apply(clause)) == Some(true))
        };

        // A join preserves validity while the child owns execution. It must not
        // make any unavailable predecessor's authority usable in the caller.
        let available = predecessors.iter().all(|(_, _, _, _, available)| *available);
        let mut clauses = Vec::new();

        for condition in conditions {
            if matches!(
                condition.kind(),
                crate::ExecutionConditionKind::Unknown | crate::ExecutionConditionKind::Boolean(true)
            ) {
                continue;
            }

            // An existing guarded claim can already hold on both paths without
            // discovering a new discriminant or adding a redundant outer guard.
            if proved(&condition) {
                let owning = owned(&condition);

                clauses.push((condition.clone(), condition, owning));
                continue;
            }

            for guard in guards
                .iter()
                .filter(|(parent, _)| owner.is_owned_projection_of(parent) || parent.is_owned_projection_of(&owner))
                .map(|(_, guard)| guard)
            {
                if inactive.contains(guard) {
                    continue;
                }

                let clause = ExecutionCondition::operation(
                    BoundOperator::LogicalOr,
                    vec![
                        ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard.clone()]),
                        condition.clone(),
                    ],
                );

                // These are actual predecessor snapshots of moved owners, not ordinary
                // equal-content substitutions for borrowed observations.
                if matches!(clause.kind(), crate::ExecutionConditionKind::Boolean(true)) {
                    continue;
                }

                if proved(&clause) {
                    let owning = owned(&clause);

                    clauses.push((condition.clone(), clause, owning));
                }
            }

            // A claim that one predecessor proves holds on that predecessor's path. A claim that an
            // earlier join already qualified by its path is kept only where both predecessors prove it,
            // so repeated joins don't nest the same claim.
            for (index, side) in sides.iter().flatten().enumerate().filter(|_| condition.last_join_path() == 0) {
                let actual = predecessors[index].1.apply(&condition);

                if proofs[index].decide(&actual) == Some(true) {
                    let owning = owning_proofs[index].decide(&actual) == Some(true);

                    let clause =
                        ExecutionCondition::operation(BoundOperator::LogicalOr, vec![side.clone(), condition.clone()]);

                    clauses.push((condition.clone(), clause, owning));
                }
            }
        }

        if !clauses.is_empty() {
            retained.push(JoinedWitness { owner, available, clauses });
        }
    }

    retained
}

/// The claims of each predecessor's witnesses, keyed by their joined owner, with the ledger owners that
/// each predecessor names them by. A claim also proposes its joined fallback and the trusted claims it contains.
fn witness_candidates(
    sources: [((&ExecutionState, &ExecutionSubstitution<'_>), &ExecutionSubstitution<'_>); 2],
) -> BTreeMap<ExecutionCondition, (BTreeSet<ExecutionCondition>, [BTreeSet<ExecutionCondition>; 2])> {
    sources
        .into_iter()
        .enumerate()
        .flat_map(|(side, ((state, substitution), proposals))| {
            state.witnesses.iter().flat_map(move |(owner, witness)| {
                let mut witness = std::sync::Arc::clone(witness);
                let mut trusted = std::borrow::Cow::Borrowed(&state.trusted_assumptions);
                let mut ordinary = std::borrow::Cow::Borrowed(&state.assumptions);

                if witness.has_guards() {
                    witness.refine(trusted.to_mut(), ordinary.to_mut(), &state.proofs);
                }

                let proof = state.proofs.proof(&trusted, &ordinary);

                witness
                    .conditions
                    .keys()
                    .filter(|condition| !witness.available || proof.decide(condition) == Some(true))
                    .map(|condition| substitution.value(condition))
                    .flat_map(|condition| {
                        // Repeated joins may qualify the same underlying claim with
                        // different path guards. Consider that claim directly, then
                        // retain it only if both actual predecessors prove it. A joined
                        // fallback is another proposal, never a rewrite of the source fact.
                        let proposed = proposals.value(&condition);

                        std::iter::once(condition.clone())
                            .chain((proposed != condition && !proposed.contains_unknown()).then_some(proposed))
                            .flat_map(|condition| {
                                let claims = condition
                                    .observations()
                                    .filter(|candidate| {
                                        matches!(candidate.kind(), crate::ExecutionConditionKind::Trusted(_))
                                    })
                                    .cloned()
                                    .collect::<Vec<_>>();

                                std::iter::once(condition).chain(claims)
                            })
                            .map(|condition| (substitution.owner(owner), side, owner, condition))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            })
        })
        .fold(
            BTreeMap::<_, (BTreeSet<_>, [BTreeSet<_>; 2])>::new(),
            |mut owners, (owner, side, source, condition)| {
                let (conditions, sources) = owners.entry(owner).or_default();

                conditions.insert(condition);
                sources[side].insert(source.clone());

                owners
            },
        )
}

/// The predecessor's evidence for a joined owner: the ledger entries that the predecessor names it by and
/// the entries of the owned values that the joined owner had on that path.
fn predecessor_evidence(
    state: &ExecutionState,
    (source, owners): (ExecutionCondition, &BTreeSet<ExecutionCondition>),
    proof: &ExecutionProof<'_>,
) -> (ExecutionAssumptions, ExecutionAssumptions, bool) {
    let mut evidence = ExecutionAssumptions::default();
    let mut owning = ExecutionAssumptions::default();
    let mut available = true;

    // A stored loan may carry its own checked clause. Its descriptor's
    // ledger entry is independent of the referent's ownership.
    let descriptor = source
        .is_reference()
        .then(|| state.witnesses.get_key_value(source.owner_identity()))
        .flatten();

    let named = owners.iter().filter_map(|owner| state.witnesses.get_key_value(owner));

    for (_, witness) in descriptor.into_iter().chain(named).chain(state.owned_witnesses([source])) {
        available &= witness.available;

        for (condition, guarantee) in witness
            .conditions
            .iter()
            .filter(|(condition, _)| !witness.available || proof.decide(condition) == Some(true))
        {
            condition.clone().assume(true, &mut evidence);

            if guarantee.witness {
                condition.clone().assume(true, &mut owning);
            }
        }
    }

    (evidence, owning, available)
}

fn joined_snapshot_proposals(
    inputs: &BTreeMap<ExecutionCondition, ExecutionCondition>,
) -> BTreeMap<ExecutionCondition, ExecutionCondition> {
    let mut proposals = BTreeMap::new();

    for (joined, source) in inputs {
        let Some(source) = corresponding_joined_source(joined, source) else {
            continue;
        };

        proposals
            .entry(source.clone())
            .and_modify(|previous| {
                if previous != joined {
                    *previous = ExecutionCondition::unknown();
                }
            })
            .or_insert_with(|| joined.clone());
    }

    proposals
}

fn corresponding_joined_source<'source>(
    joined: &ExecutionCondition,
    source: &'source ExecutionCondition,
) -> Option<&'source ExecutionCondition> {
    use crate::ExecutionConditionKind as Kind;

    let mut joined = joined;
    let original_source = source.computed_value();
    let mut source = original_source;
    let mut projected = false;

    loop {
        match (joined.kind(), source.kind()) {
            (Kind::Projection(joined_field, joined_base), Kind::Projection(source_field, source_base))
                if joined_field == source_field =>
            {
                joined = joined_base;
                source = source_base;
                projected = true;
            }
            (Kind::Joined(..), Kind::Constructed(base, _))
                if matches!(base.kind(), Kind::PostState(..) | Kind::Joined(..)) =>
            {
                return Some(if projected {
                    original_source
                } else {
                    base
                });
            }
            (Kind::Joined(..), Kind::PostState(..) | Kind::Joined(..)) => {
                return Some(original_source);
            }
            _ => return None,
        }
    }
}

fn inactive_guards<'guard>(
    guards: impl Iterator<Item = &'guard ExecutionCondition>,
    inputs: [&SnapshotSubstitution<'_>; 2],
    proofs: &[ExecutionProof<'_>; 2],
    facts: &mut Vec<(ExecutionCondition, bool)>,
) -> BTreeSet<ExecutionCondition> {
    let mut inactive = BTreeSet::new();

    for guard in guards {
        let negated = ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard.clone()]);

        if proofs
            .iter()
            .zip(inputs)
            .all(|(proof, inputs)| proof.decide(&inputs.apply(&negated)) == Some(true))
        {
            // Both actual predecessors establish the ordinary fact, independently of any owner.
            // Keeping it once avoids manufacturing every vacuously guarded carrier promise.
            inactive.insert(guard.clone());
            facts.push((guard.clone(), false));
        }
    }

    inactive
}

fn conditional_aliases(
    sources: [(&ExecutionState, &ExecutionSubstitution<'_>); 2],
    inputs: [&SnapshotSubstitution<'_>; 2],
    (guards, sides): (&BTreeSet<&ExecutionCondition>, Option<&[ExecutionCondition; 2]>),
    inactive: &BTreeSet<ExecutionCondition>,
    proofs: &[ExecutionProof<'_>; 2],
    facts: &mut Vec<(ExecutionCondition, bool)>,
) {
    let (stable, _) = super::merge::stable_observations(sources[0].0, sources[1].0);

    let mut aliases = BTreeSet::new();

    let proved = |condition: &ExecutionCondition| {
        proofs
            .iter()
            .zip(inputs)
            .all(|(proof, inputs)| proof.decide(&inputs.apply(condition)) == Some(true))
    };

    for value in stable.into_iter().take(ExecutionCondition::WORK_LIMIT) {
        let Some((_, copied)) = value.storage_contents() else {
            continue;
        };

        if copied.is_reference() || copied.observes_live(None) {
            continue;
        }

        for (_, substitution) in sources {
            let target = substitution.value(copied);

            if target == *copied || target.is_reference() {
                continue;
            }

            let alias = ExecutionCondition::value_alias(copied.clone(), target);

            if matches!(
                alias.kind(),
                crate::ExecutionConditionKind::Boolean(_) | crate::ExecutionConditionKind::Unknown
            ) {
                continue;
            }

            if proved(&alias) {
                aliases.insert(alias);
                continue;
            }

            for guard in guards.iter().take(ExecutionCondition::WORK_LIMIT) {
                if inactive.contains(*guard) {
                    continue;
                }

                let clause = ExecutionCondition::operation(
                    BoundOperator::LogicalOr,
                    vec![
                        ExecutionCondition::operation(BoundOperator::LogicalNot, vec![(*guard).clone()]),
                        alias.clone(),
                    ],
                );

                if proved(&clause) {
                    aliases.insert(clause);
                }
            }

            // An alias that one predecessor proves holds on that predecessor's path.
            for ((proof, inputs), side) in proofs.iter().zip(inputs).zip(sides.into_iter().flatten()) {
                if proof.decide(&inputs.apply(&alias)) == Some(true) {
                    aliases.insert(ExecutionCondition::operation(
                        BoundOperator::LogicalOr,
                        vec![side.clone(), alias.clone()],
                    ));
                }
            }
        }
    }

    facts.extend(aliases.into_iter().map(|condition| (condition, true)));
}

/// Keep the same proven clause on its complete carrier after identity renaming.
pub(super) fn retain_conditional_guarantees(
    left: &mut ExecutionState,
    right: &mut ExecutionState,
    conditions: &[JoinedWitness],
) {
    for JoinedWitness { owner, available, clauses } in conditions {
        // Publication can insert this owner, but cannot change the retained value graph.
        let carriers = [&*left, &*right].map(|state| {
            let roots = state.witness_snapshots([owner.clone()]);

            state
                .witnesses
                .keys()
                .chain(std::iter::once(owner))
                .filter(|carrier| roots.retains_owner(carrier))
                .cloned()
                .collect::<BTreeSet<_>>()
        });

        for (original, condition, owning) in clauses {
            let mut guarantee = crate::execution_guarantees::ExecutionGuarantee::default();
            let mut dependencies = BTreeSet::new();

            for (state, carriers) in [&*left, &*right].into_iter().zip(&carriers) {
                // Read current evidence so earlier clauses keep their original publication effects.
                for witness in carriers.iter().filter_map(|carrier| state.witnesses.get(carrier)) {
                    dependencies.extend(witness.dependencies.iter().cloned());

                    guarantee.witness |= witness.conditions.get(original).is_some_and(|bound| bound.witness);

                    // A predecessor can prove the clause through a differently guarded
                    // premise. Preserve every matching address bound on that carrier.
                    for source in witness.conditions.values() {
                        for (address, owners) in source
                            .addresses
                            .iter()
                            .filter(|(address, _)| condition.observes_trusted(address))
                        {
                            guarantee
                                .addresses
                                .entry(address.clone())
                                .or_default()
                                .extend(owners.iter().cloned());
                        }
                    }
                }
            }

            guarantee.witness |= *owning;

            for state in [&mut *left, &mut *right] {
                let witness = state.witnesses.entry(owner.clone()).or_default();

                if !dependencies.is_subset(&witness.dependencies) {
                    std::sync::Arc::make_mut(witness)
                        .dependencies
                        .extend(dependencies.iter().cloned());
                }

                witness.carry(condition, guarantee.witness, &guarantee.addresses);

                if !available {
                    std::sync::Arc::make_mut(witness).available = false;
                } else {
                    condition.clone().assume(true, &mut state.trusted_assumptions);
                }
            }
        }
    }
}

pub(in crate::analysis::guarantee) fn owned_alternatives(
    left: (&ExecutionState, &ExecutionCondition),
    right: (&ExecutionState, &ExecutionCondition),
    joined: &ExecutionCondition,
) -> bray_symbols::DependencyOwnedResult<bray_bound_tree::StorageProjection, ExecutionCondition> {
    let layouts = [left, right].map(|(state, source)| state.owned_result(source));

    if layouts.iter().all(bray_symbols::DependencyOwnedResult::is_empty) {
        return bray_symbols::DependencyOwnedResult::default();
    }

    let mut guards = BTreeSet::new();

    let inputs = join_snapshots(
        [left.0, right.0],
        JoinedValues {
            current: &BTreeMap::new(),
            results: [([Some(left.1), Some(right.1)], joined)],
            collected: None,
        },
        &mut guards,
    );

    bray_symbols::DependencyOwnedResult::choice([(left.0, right.0), (right.0, left.0)].into_iter().zip(inputs).zip(layouts).map(
        |(((state, other), inputs), mut result)| {
            let snapshots = SnapshotSubstitution::new(&inputs);

            for (condition, holds) in state.assumptions.difference(&other.assumptions) {
                if matches!(condition.kind(), crate::ExecutionConditionKind::Input(place) if place.is_callable_input()) {
                    let condition = if *holds { condition.clone() } else { ExecutionCondition::operation(BoundOperator::LogicalNot, vec![condition.clone()]) };

                    result = bray_symbols::DependencyOwnedResult::case(condition, result);
                }
            }

            for (_, guard) in &guards {
                if let Some(holds) = snapshots.apply(guard)
                    .prove_ordinary(&state.assumptions, Some(&state.proofs))
                {
                    let condition = if holds { guard.clone() } else {
                        ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard.clone()])
                    };

                    result = bray_symbols::DependencyOwnedResult::case(condition, result);
                }
            }

            result
        },
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use bray_bound_tree::BoundOperator;

    use super::{JoinedValues, conditional_facts};
    use crate::analysis::guarantee::state::ExecutionState;
    use crate::{ExecutionCondition, ExecutionPlace, ValueName};

    #[test]
    fn join_publication_retains_carrier_edges_but_reads_current_evidence() {
        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(ordinal)));
        let owner = input(0);
        let address = input(1);
        let claim = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(address.clone())));
        let first = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![input(2), claim.clone()]);
        let last = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![input(3), first.clone()]);
        let dependency = ExecutionPlace::slot(1);
        let unrelated = ExecutionPlace::slot(9);

        for available in [false, true] {
            let mut left = ExecutionState::default();
            let mut right = ExecutionState::default();

            left.carry_guarantee(owner.clone(), claim.clone());

            let source = Arc::make_mut(left.witnesses.get_mut(&owner).expect("owner retains its guarantee"));

            source.available = available;
            source.dependencies.insert(dependency.clone());

            source
                .conditions
                .get_mut(&claim)
                .expect("carried clause exists")
                .addresses
                .insert(address.clone(), BTreeSet::from([dependency.clone()]));

            for state in [&mut left, &mut right] {
                state.carry_guarantee(input(9), claim.clone());

                let outside = Arc::make_mut(state.witnesses.get_mut(&input(9)).expect("independent carrier exists"));

                outside.dependencies.insert(unrelated.clone());

                outside
                    .conditions
                    .get_mut(&claim)
                    .expect("independent clause exists")
                    .addresses
                    .insert(address.clone(), BTreeSet::from([unrelated.clone()]));
            }

            super::retain_conditional_guarantees(
                &mut left,
                &mut right,
                &[super::JoinedWitness {
                    owner: owner.clone(),
                    available,
                    clauses: vec![
                        (claim.clone(), first.clone(), true),
                        (first.clone(), last.clone(), true),
                    ],
                }],
            );

            for state in [&left, &right] {
                let witness = &state.witnesses[&owner];

                assert_eq!(witness.available, available);

                assert!(
                    witness.conditions[&last].witness,
                    "the earlier clause supplies current evidence on the new owner"
                );

                assert_eq!(witness.dependencies, BTreeSet::from([dependency.clone()]));

                assert_eq!(
                    witness.conditions[&last].addresses[&address],
                    BTreeSet::from([dependency.clone()])
                );

                assert_eq!(state.trusted_assumptions.contains(&(last.clone(), true)), available);
            }
        }
    }

    #[test]
    fn opposite_join_guards_do_not_manufacture_carrier_promises() {
        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(ordinal)));
        let place = ExecutionPlace::slot(0);
        let owner = input(0);
        let guard = input(1);
        let negated = ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard.clone()]);

        let claim = ExecutionCondition::operation(
            BoundOperator::LogicalOr,
            vec![
                negated.clone(),
                ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(2)))),
            ],
        );

        let mut left = ExecutionState::default();
        let mut right = ExecutionState::default();

        for state in [&mut left, &mut right] {
            state.assign(place.clone(), owner.clone());
        }

        guard.clone().assume(false, &mut left.assumptions);
        guard.clone().assume(true, &mut right.assumptions);
        left.carry_guarantee(owner.clone(), claim.clone());
        claim.assume(true, &mut left.trusted_assumptions);

        let availability = BTreeSet::from([(owner.clone(), guard), (owner, negated)]);
        let empty = BTreeMap::new();
        let substitution = crate::execution_guarantees::ExecutionSubstitution::new(&empty, &empty);
        let mut facts = Vec::new();

        let retained = conditional_facts(
            (&left, &substitution),
            (&right, &substitution),
            JoinedValues {
                current: &BTreeMap::new(),
                results: [],
                collected: None,
            },
            &availability,
            None,
            &mut facts,
        );

        assert!(retained.is_empty(), "an ordinary tautology establishes no carrier authority");
    }

    #[test]
    fn opposite_join_guards_recover_a_claim_proved_by_both_carriers() {
        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(ordinal)));
        let place = ExecutionPlace::slot(0);
        let owner = input(0);
        let guard = input(1);
        let trusted = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(2))));

        let left_clause = ExecutionCondition::operation(
            BoundOperator::LogicalOr,
            vec![
                ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard.clone()]),
                trusted.clone(),
            ],
        );

        let right_clause =
            ExecutionCondition::operation(BoundOperator::LogicalOr, vec![guard.clone(), trusted.clone()]);

        let mut left = ExecutionState::default();
        let mut right = ExecutionState::default();

        for state in [&mut left, &mut right] {
            state.assign(place.clone(), owner.clone());
        }

        guard.clone().assume(true, &mut left.assumptions);
        guard.clone().assume(false, &mut right.assumptions);
        left.carry_guarantee(owner.clone(), left_clause.clone());
        right.carry_guarantee(owner.clone(), right_clause.clone());
        left_clause.assume(true, &mut left.trusted_assumptions);
        right_clause.assume(true, &mut right.trusted_assumptions);

        let empty = BTreeMap::new();
        let substitution = crate::execution_guarantees::ExecutionSubstitution::new(&empty, &empty);
        let mut facts = Vec::new();

        let retained = conditional_facts(
            (&left, &substitution),
            (&right, &substitution),
            JoinedValues {
                current: &BTreeMap::new(),
                results: [],
                collected: None,
            },
            &BTreeSet::new(),
            None,
            &mut facts,
        );

        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].owner, owner);
        assert!(retained[0].clauses.contains(&(trusted.clone(), trusted.clone(), true)));

        super::retain_conditional_guarantees(&mut left, &mut right, &retained);

        for state in [&left, &right] {
            assert!(state.witnesses[&owner].conditions[&trusted].witness);
        }
    }

    #[test]
    fn common_inactive_guards_publish_truth_without_phantom_carrier_promises() {
        let place = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let guard = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));

        let claim = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::new(
            crate::ExecutionConditionKind::Input(ValueName::slot(2)),
        ))));

        let mut left = ExecutionState::default();
        let mut right = ExecutionState::default();

        for state in [&mut left, &mut right] {
            state.assign(place.clone(), owner.clone());
            guard.clone().assume(false, &mut state.assumptions);
        }

        left.carry_guarantee(owner.clone(), claim.clone());
        claim.assume(true, &mut left.trusted_assumptions);

        let availability = BTreeSet::from([
            (owner.clone(), guard.clone()),
            (
                owner,
                ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard.clone()]),
            ),
        ]);

        let empty = BTreeMap::new();
        let mut facts = Vec::new();

        let retained = conditional_facts(
            (&left, &crate::execution_guarantees::ExecutionSubstitution::new(&empty, &empty)),
            (&right, &crate::execution_guarantees::ExecutionSubstitution::new(&empty, &empty)),
            JoinedValues {
                current: &BTreeMap::new(),
                results: [],
                collected: None,
            },
            &availability,
            None,
            &mut facts,
        );

        assert!(retained.is_empty());
        assert!(facts.contains(&(guard, false)));
    }
}
