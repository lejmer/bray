use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::memo::{ConditionMemo, cached_condition};
use super::{ExecutionCondition, GuardSubstitution};
use crate::execution_guarantees::assumptions::AssumedFacts;
use crate::execution_guarantees::solver::{FactGroups, Facts, Range, ValueTypes};
use crate::execution_guarantees::witness::WitnessConditions;
use crate::execution_guarantees::{ExecutionAssumptions, ExecutionWitness};

type Conditions = BTreeSet<(ExecutionCondition, bool)>;

/// Equal values by the value that stands for them.
type Equalities = Arc<BTreeMap<ExecutionCondition, ExecutionCondition>>;

/// A witness, retained so its address is not reused, and its refined conditions.
type RefinedWitness = (Arc<ExecutionWitness>, Arc<WitnessConditions>);

/// What the facts of one state establish.
struct PreparedFacts {
    facts: Facts,
    known: OnceLock<Conditions>,
    positive: OnceLock<HashSet<ExecutionCondition>>,
    guards: OnceLock<GuardSubstitution>,
    equalities: Mutex<HashMap<Option<bray_bound_tree::BoundExpressionId>, Equalities>>,
    rewritten: OnceLock<Arc<[ExecutionAssumptions; 2]>>,
    refined: ConditionMemo<Arc<[ExecutionCondition]>>,
    witnesses: Mutex<HashMap<usize, RefinedWitness>>,
}

impl PreparedFacts {
    fn new(trusted: &Conditions, ordinary: &Conditions, bounds: &Conditions) -> Self {
        // Ordinary facts are no evidence for a trusted condition.
        let ordinary = ordinary.iter().filter(|(condition, _)| !condition.contains_trusted());
        let facts = Facts::new(trusted.iter().chain(ordinary).chain(bounds));

        Self {
            facts,
            known: OnceLock::new(),
            positive: OnceLock::new(),
            guards: OnceLock::new(),
            equalities: Mutex::default(),
            rewritten: OnceLock::new(),
            refined: Mutex::default(),
            witnesses: Mutex::default(),
        }
    }
}

type Snapshots = [Weak<AssumedFacts>; 2];

/// Prepared facts with the snapshots whose addresses identify them.
type RetainedFacts = (Snapshots, Arc<PreparedFacts>);

/// Everything that one analysis has proven so far.
#[derive(Default)]
pub(crate) struct ExecutionProofCache {
    groups: FactGroups,
    /// Prepared facts by the addresses of their snapshots. A weak reference keeps the address from being used again.
    facts: Mutex<HashMap<[usize; 2], RetainedFacts>>,
}

impl std::fmt::Debug for ExecutionProofCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ExecutionProofCache").finish_non_exhaustive()
    }
}

// Memoization is not part of semantic flow-state identity.
impl PartialEq for ExecutionProofCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ExecutionProofCache {}

impl ExecutionProofCache {
    pub(crate) fn new(types: Arc<ValueTypes>) -> Self {
        Self {
            groups: FactGroups::new(types),
            facts: Mutex::default(),
        }
    }

    pub(crate) fn types(&self) -> Arc<ValueTypes> {
        self.groups.types()
    }

    pub(crate) fn ordinary_proof<'a>(&'a self, ordinary: &'a ExecutionAssumptions) -> ExecutionProof<'a> {
        static EMPTY: std::sync::LazyLock<ExecutionAssumptions> =
            std::sync::LazyLock::new(ExecutionAssumptions::default);

        self.proof(&EMPTY, ordinary)
    }

    pub(crate) fn proof<'a>(
        &'a self,
        trusted: &'a ExecutionAssumptions,
        ordinary: &'a ExecutionAssumptions,
    ) -> ExecutionProof<'a> {
        ExecutionProof {
            trusted,
            ordinary,
            bounds: ordinary.bounds(),
            cache: Some((self, trusted, ordinary)),
            groups: OnceCell::new(),
            prepared: OnceCell::new(),
        }
    }

    /// Equal values by the value that stands for them. A value whose scope ends here never does.
    pub(crate) fn equalities(
        &self,
        ordinary: &ExecutionAssumptions,
        expiring: Option<bray_bound_tree::BoundExpressionId>,
    ) -> Equalities {
        let proof = self.ordinary_proof(ordinary);
        let facts = proof.facts();

        if let Some(result) = facts
            .equalities
            .lock()
            .expect("equality cache lock is not poisoned")
            .get(&expiring)
        {
            return Arc::clone(result);
        }

        let result = Arc::new(ExecutionCondition::equalities(ordinary.iter().chain(proof.known()), expiring));

        facts
            .equalities
            .lock()
            .expect("equality cache lock is not poisoned")
            .insert(expiring, Arc::clone(&result));

        result
    }

    /// The trusted and ordinary facts in the form that trusted requirements use.
    pub(crate) fn rewritten(
        &self,
        trusted: &ExecutionAssumptions,
        ordinary: &ExecutionAssumptions,
        rewrite: impl Fn(&ExecutionCondition) -> ExecutionCondition,
    ) -> Arc<[ExecutionAssumptions; 2]> {
        Arc::clone(self.prepare(trusted, ordinary).rewritten.get_or_init(|| {
            Arc::new(
                [trusted, ordinary]
                    .map(|facts| facts.iter().map(|(condition, holds)| (rewrite(condition), *holds)).collect()),
            )
        }))
    }

    pub(crate) fn refined_witness(
        &self,
        witness: &Arc<ExecutionWitness>,
        trusted: &ExecutionAssumptions,
        ordinary: &ExecutionAssumptions,
    ) -> Arc<WitnessConditions> {
        let proof = self.proof(trusted, ordinary);
        let facts = proof.facts();
        let key = Arc::as_ptr(witness).addr();

        if let Some((_, result)) = facts
            .witnesses
            .lock()
            .expect("witness refinement cache lock is not poisoned")
            .get(&key)
        {
            return Arc::clone(result);
        }

        let result = Arc::new(witness.derived_conditions(&proof, ordinary, self));

        // Retaining the immutable source prevents address reuse and forces later changes onto another allocation.
        facts
            .witnesses
            .lock()
            .expect("witness refinement cache lock is not poisoned")
            .insert(key, (Arc::clone(witness), Arc::clone(&result)));

        result
    }

    fn prepare(&self, trusted: &ExecutionAssumptions, ordinary: &ExecutionAssumptions) -> Arc<PreparedFacts> {
        let snapshots = [trusted, ordinary].map(ExecutionAssumptions::snapshot);
        let key = snapshots.map(|snapshot| Arc::as_ptr(snapshot).addr());
        let mut facts = self.facts.lock().expect("analysis proof cache lock is not poisoned");

        let (_, prepared) = facts.entry(key).or_insert_with(|| {
            (
                snapshots.map(Arc::downgrade),
                Arc::new(PreparedFacts::new(trusted, ordinary, ordinary.bounds())),
            )
        });

        Arc::clone(prepared)
    }
}

/// Decides conditions from the facts of one state.
pub(crate) struct ExecutionProof<'a> {
    trusted: &'a Conditions,
    ordinary: &'a Conditions,
    /// What the size limit adds to the trusted evidence of the ordinary facts.
    bounds: &'a Conditions,
    cache: Option<(&'a ExecutionProofCache, &'a ExecutionAssumptions, &'a ExecutionAssumptions)>,
    groups: OnceCell<FactGroups>,
    prepared: OnceCell<Arc<PreparedFacts>>,
}

impl<'a> ExecutionProof<'a> {
    pub(crate) fn new(trusted: &'a Conditions, ordinary: &'a Conditions) -> Self {
        static NO_BOUNDS: Conditions = BTreeSet::new();

        Self {
            trusted,
            ordinary,
            bounds: &NO_BOUNDS,
            cache: None,
            groups: OnceCell::new(),
            prepared: OnceCell::new(),
        }
    }

    pub(crate) fn with_types(
        trusted: &'a Conditions,
        ordinary: &'a ExecutionAssumptions,
        types: Arc<ValueTypes>,
    ) -> Self {
        Self {
            trusted,
            ordinary,
            bounds: ordinary.bounds(),
            cache: None,
            groups: FactGroups::new(types).into(),
            prepared: OnceCell::new(),
        }
    }

    pub(in crate::execution_guarantees) fn cache(&self) -> Option<&ExecutionProofCache> {
        self.cache.map(|(cache, _, _)| cache)
    }

    fn groups(&self) -> &FactGroups {
        self.cache
            .map_or_else(|| self.groups.get_or_init(FactGroups::default), |(cache, _, _)| &cache.groups)
    }

    fn facts(&self) -> &PreparedFacts {
        self.prepared.get_or_init(|| match self.cache {
            Some((cache, trusted, ordinary)) => cache.prepare(trusted, ordinary),
            None => Arc::new(PreparedFacts::new(self.trusted, self.ordinary, self.bounds)),
        })
    }

    fn known(&self) -> &Conditions {
        let facts = self.facts();

        facts.known.get_or_init(|| facts.facts.known(self.groups()))
    }

    /// Whether the condition holds, or nothing when the facts don't say.
    pub(crate) fn decide(&self, condition: &ExecutionCondition) -> Option<bool> {
        match condition.kind() {
            super::ExecutionConditionKind::Boolean(value) => Some(*value),
            super::ExecutionConditionKind::Unknown => None,
            _ => self.facts().facts.decide(condition, self.groups()),
        }
    }

    /// The integers that a value can be, or nothing when the facts contradict each other.
    pub(crate) fn range(&self, value: &ExecutionCondition) -> Option<Range> {
        self.facts().facts.range(value, self.groups())
    }

    pub(crate) fn proves(&self, condition: &ExecutionCondition) -> bool {
        self.decide(condition) == Some(true)
    }

    /// Whether a requirement holds. Code that can't run satisfies every requirement without trusted conditions.
    pub(crate) fn satisfies(&self, requirement: &ExecutionCondition) -> bool {
        self.proves(requirement) || !requirement.contains_trusted() && self.facts().facts.contradict(self.groups())
    }

    pub(crate) fn can_assume(&self, condition: &ExecutionCondition, value: bool) -> bool {
        self.decide(condition) != Some(!value)
    }

    /// Owning authority must require trusted evidence under this same ordinary scope.
    pub(crate) fn owns_condition(&self, condition: &ExecutionCondition) -> bool {
        self.proves(condition)
            && match self.cache {
                Some((cache, _, ordinary)) => !cache.ordinary_proof(ordinary).proves(condition),
                None => condition.prove(self.ordinary) != Some(true),
            }
    }

    /// Read ordinary consequences without publishing them as new flow premises.
    pub(crate) fn ordinary_facts(&self) -> impl Iterator<Item = &(ExecutionCondition, bool)> {
        self.ordinary
            .union(self.known())
            .filter(|(condition, _)| !condition.contains_trusted())
    }

    /// Every condition that the facts mention and prove, including those that follow from conditional facts.
    pub(crate) fn established(&self) -> impl Iterator<Item = &ExecutionCondition> {
        self.known().iter().filter(|(_, holds)| *holds).map(|(condition, _)| condition)
    }

    pub(in crate::execution_guarantees) fn ordinary_premises(&self) -> &Conditions {
        self.ordinary
    }

    /// Actual ordinary branch premises with opposite values on the other predecessor.
    pub(in crate::execution_guarantees) fn distinguishing_facts(&self, other: &Self) -> Conditions {
        self.ordinary
            .iter()
            .filter(|(condition, holds)| other.ordinary.contains(&(condition.clone(), !holds)))
            .cloned()
            .collect()
    }

    /// Read guard-discharge consequences from this exact carrier's established clauses.
    pub(crate) fn refined_observations(&self, condition: &ExecutionCondition) -> Arc<[ExecutionCondition]> {
        let facts = self.facts();

        cached_condition(&facts.refined, condition, || {
            let positive = facts.positive.get_or_init(|| {
                self.known()
                    .iter()
                    .filter(|(_, holds)| *holds)
                    .map(|(condition, _)| condition.clone())
                    .collect()
            });

            if !positive.contains(condition) {
                return Arc::from([]);
            }

            let ordinary = facts.guards.get_or_init(|| {
                GuardSubstitution::new(
                    self.known()
                        .iter()
                        .chain(self.ordinary.iter())
                        .filter(|(condition, _)| !condition.contains_trusted())
                        .map(|(condition, holds)| (condition, ExecutionCondition::boolean(*holds))),
                )
            });

            let normalized = ordinary.apply(condition);
            let normalized = (normalized != *condition && normalized.contains_trusted()).then_some(normalized);

            let established = std::iter::once(condition)
                .chain(condition.observations().skip(1).filter(|observed| positive.contains(*observed)));

            normalized
                .iter()
                .chain(established.filter(|observed| {
                    (!observed.contains_trusted()
                        || matches!(observed.kind(), crate::ExecutionConditionKind::Trusted(_)))
                        && Some(*observed) != normalized.as_ref()
                }))
                .cloned()
                .collect::<Vec<_>>()
                .into()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use bray_bound_tree::BoundOperator::{Less, LogicalNot, LogicalOr};

    use super::{ExecutionCondition, ExecutionProofCache};
    use crate::{ExecutionPlace, ValueName};

    #[test]
    fn equality_results_retain_exact_ordinary_scope_and_expiry_preference() {
        let (_, expressions) = crate::test_support::integer_expression_unit(bray_bound_tree::BoundUnitId::new(0), 2);

        let left = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0]));
        let right = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[1]));
        let guard = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));
        let alias = ExecutionCondition::value_alias(left.clone(), right.clone());

        let clause = ExecutionCondition::operation(
            LogicalOr,
            vec![
                ExecutionCondition::operation(LogicalNot, vec![guard.clone()]),
                alias,
            ],
        );

        let cache = ExecutionProofCache::default();
        let mut ordinary = super::ExecutionAssumptions::from([(clause, true)]);
        let inactive = cache.equalities(&ordinary, None);

        assert!(inactive.is_empty());

        guard.assume(true, &mut ordinary);

        let active = cache.equalities(&ordinary, None);
        let expiring = cache.equalities(&ordinary, Some(expressions[0]));

        assert_eq!(right.with_equalities(&active), left);
        assert_eq!(left.with_equalities(&expiring), right);
        assert!(inactive.is_empty(), "later evidence cannot mutate an earlier result");

        for expiry in [None, Some(expressions[0]), Some(expressions[1])] {
            let actual = cache.equalities(&ordinary, expiry);
            let copied = ordinary.clone();

            assert!(Arc::ptr_eq(&actual, &cache.equalities(&copied, expiry)));
        }

        ordinary.retain(|(condition, _)| {
            matches!(condition.kind(), crate::ExecutionConditionKind::Operation(LogicalOr, _))
        });

        assert!(
            cache.equalities(&ordinary, None).is_empty(),
            "removed guard truth cannot reuse active bindings"
        );
    }

    #[test]
    fn analysis_preparation_reuses_exact_inputs_without_reusing_changed_authority() {
        let input = |index| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(index)));
        let claim = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(1))));
        let guard = input(0);

        let clause = ExecutionCondition::operation(
            LogicalOr,
            vec![
                ExecutionCondition::operation(LogicalNot, vec![guard.clone()]),
                claim.clone(),
            ],
        );

        let facts = super::ExecutionAssumptions::from([(clause.clone(), true)]);

        let ordinary = super::ExecutionAssumptions::from([
            (guard.clone(), true),
            (ExecutionCondition::operation(Less, vec![input(11), input(12)]), true),
            (ExecutionCondition::operation(Less, vec![input(12), input(13)]), true),
        ]);

        let cache = ExecutionProofCache::default();
        let proof = cache.proof(&facts, &ordinary);

        assert_eq!(proof.decide(&claim), Some(true));

        let copied = facts.clone();
        let prepared = proof.prepared.get().expect("guarded claim prepares its evidence");
        let same = cache.proof(&copied, &ordinary);

        assert!(same.proves(&claim));

        assert!(Arc::ptr_eq(
            prepared,
            same.prepared.get().expect("same inputs find preparation")
        ));

        let mut unchanged = copied.clone();

        unchanged.extend(copied.iter().cloned());
        unchanged.retain(|_| true);

        assert!(unchanged.shares_storage(&copied), "no-op updates retain the immutable scope");

        let mut changed_inputs = ordinary.clone();

        changed_inputs.retain(|(condition, _)| condition != &guard);
        changed_inputs.insert((guard.clone(), false));

        assert!(!changed_inputs.shares_storage(&ordinary));
        assert!(!cache.proof(&facts, &changed_inputs).proves(&claim));

        assert_eq!(
            proof.decide(&claim),
            Some(true),
            "updating a clone cannot mutate cached authority"
        );

        let mut extra_facts = facts.clone();

        extra_facts.insert((
            ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(7)))),
            true,
        ));

        for (trusted, ordinary) in [
            (&facts, &changed_inputs),
            (&extra_facts, &ordinary),
            (&ordinary, &facts),
        ] {
            for goal in [&clause, &claim, &guard] {
                assert_eq!(
                    cache.proof(trusted, ordinary).decide(goal),
                    super::ExecutionProof::new(trusted, ordinary).decide(goal)
                );
            }
        }

        let observations = proof.refined_observations(&clause);

        assert!(observations.contains(&claim));
        assert!(Arc::ptr_eq(&observations, &same.refined_observations(&clause)));

        let address = input(1);
        let owner = ExecutionPlace::slot(20);

        let guarantee = crate::execution_guarantees::ExecutionGuarantee {
            witness: true,
            addresses: [
                (address.clone(), BTreeSet::from([owner.clone()])),
                (input(3), BTreeSet::from([owner.clone()])),
            ]
            .into(),
        };

        let witness = Arc::new(super::ExecutionWitness {
            conditions: [(clause.clone(), guarantee)].into(),
            ..Default::default()
        });

        let refined = cache.refined_witness(&witness, &facts, &ordinary);

        assert!(refined[&claim].witness);

        assert_eq!(
            refined[&claim].addresses,
            [(address.clone(), BTreeSet::from([owner.clone()]))].into()
        );

        assert!(Arc::ptr_eq(&refined, &cache.refined_witness(&witness, &copied, &ordinary)));

        let mut changed = Arc::clone(&witness);

        let metadata = Arc::make_mut(&mut changed)
            .conditions
            .get_mut(&clause)
            .expect("original carried clause");

        metadata.witness = false;
        metadata.addresses.clear();

        let changed_result = cache.refined_witness(&changed, &facts, &ordinary);

        assert!(!changed_result[&claim].witness);
        assert!(changed_result[&claim].addresses.is_empty());

        assert!(
            refined[&claim].witness,
            "changed witness metadata cannot mutate an earlier result"
        );

        std::thread::scope(|threads| {
            for active in [false, true] {
                let cache = &cache;
                let facts = &facts;
                let claim = &claim;
                let guard = guard.clone();
                let clause = &clause;
                let witness = &witness;

                threads.spawn(move || {
                    let ordinary = super::ExecutionAssumptions::from([(guard, active)]);
                    let proof = cache.proof(facts, &ordinary);

                    assert_eq!(proof.decide(claim) == Some(true), active);
                    assert_eq!(proof.refined_observations(clause).contains(claim), active);
                    assert_eq!(cache.refined_witness(witness, facts, &ordinary).contains_key(claim), active);
                });
            }
        });

        let empty = super::ExecutionAssumptions::default();

        assert!(
            !cache.proof(&empty, &ordinary).proves(&claim),
            "removing qualified evidence revokes authority"
        );

        assert!(
            !cache.refined_witness(&witness, &empty, &ordinary).contains_key(&claim),
            "removed evidence cannot reuse a refinement"
        );

        assert!(
            !cache.proof(&ordinary, &facts).proves(&claim),
            "swapping evidence roles cannot qualify an ordinary occurrence"
        );

        assert!(
            !cache
                .proof(&facts, &ordinary)
                .proves(&ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(
                    input(2)
                )))),
            "another owner has no matching evidence"
        );

        let other_claim = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(input(2))));

        let other_clause = ExecutionCondition::operation(
            LogicalOr,
            vec![
                ExecutionCondition::operation(LogicalNot, vec![guard.clone()]),
                other_claim.clone(),
            ],
        );

        let colliding = super::ExecutionAssumptions::from([(other_clause, true)]);
        let other_owner = cache.proof(&colliding, &ordinary);

        assert!(other_owner.proves(&other_claim));
        assert!(!other_owner.proves(&claim), "same-shaped facts cannot merge owner evidence");

        assert!(!Arc::ptr_eq(
            prepared,
            other_owner.prepared.get().expect("another owner prepares distinct evidence")
        ));

        let independent = ExecutionProofCache::default();
        let other = independent.proof(&facts, &ordinary);

        assert!(other.proves(&claim));

        assert!(!Arc::ptr_eq(
            prepared,
            other.prepared.get().expect("independent analysis prepares its own evidence")
        ));
    }

    #[test]
    fn size_limit_bounds_reach_proofs_but_stay_out_of_premises() {
        let input = |index| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(index)));
        let bound = ExecutionCondition::operation(bray_bound_tree::BoundOperator::LessEqual, vec![input(0), input(1)]);
        let cache = ExecutionProofCache::default();

        let mut derived = super::ExecutionAssumptions::default();

        derived.insert_bound(bound.clone());

        assert!(derived.is_empty(), "a bound is no premise, so no outcome guard publishes it");
        assert!(cache.ordinary_proof(&derived).proves(&bound));
        assert_eq!(bound.prove_ordinary(&derived, None), Some(true));

        let mut branched = super::ExecutionAssumptions::from([(bound.clone(), true)]);
        let mut joined = derived.clone();

        assert!(!joined.clone().intersect_with(&derived));
        assert!(joined.intersect_with(&branched));

        assert!(
            joined.contains(&(bound.clone(), true)),
            "a branch on the same condition keeps its guard after a join"
        );

        assert!(joined.bounds().is_empty());

        assert!(branched.intersect_with(&super::ExecutionAssumptions::default()));

        assert!(
            !cache.ordinary_proof(&branched).proves(&bound),
            "a join with a path that lacks the bound drops it"
        );

        derived.retain(|(condition, _)| *condition != bound);

        assert!(derived.bounds().is_empty(), "invalidating a value also drops the bounds on it");
        assert!(!cache.ordinary_proof(&derived).proves(&bound));
    }
}
