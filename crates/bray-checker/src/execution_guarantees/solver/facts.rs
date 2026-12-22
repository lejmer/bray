use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use hashbrown::{HashMap, HashSet};

use super::super::ExecutionCondition;
use super::graph::Graph;
use super::order::NameLevels;
use super::types::ValueTypes;

type Fact = (ExecutionCondition, bool);

/// What facts that share values say together, as far as something asked for it.
#[derive(Default)]
struct Group {
    contradicts: Option<bool>,
    answers: HashMap<ExecutionCondition, Option<bool>>,
}

/// A group that the states with the same facts share.
type SharedGroup = Arc<Mutex<Group>>;

/// The groups of one analysis. Most states only differ in a few of them.
#[derive(Default)]
pub(crate) struct FactGroups {
    types: Arc<ValueTypes>,
    names: Arc<NameLevels>,
    groups: Mutex<HashMap<Vec<usize>, SharedGroup>>,
    /// Graphs by their first fact. One group mostly has a few facts more than the group that was asked before it, so its
    /// graph only learns those.
    graphs: Mutex<HashMap<usize, Graph>>,
    /// Keeps each condition in the keys, so that no other condition gets its address.
    conditions: Mutex<HashMap<usize, ExecutionCondition>>,
}

impl FactGroups {
    pub(crate) fn new(types: Arc<ValueTypes>) -> Self {
        Self { types, ..Self::default() }
    }

    pub(crate) fn types(&self) -> Arc<ValueTypes> {
        Arc::clone(&self.types)
    }

    /// Records that a body gives a name the result of a calculation, before anything asks about the name.
    pub(crate) fn name_result(&self, name: &ExecutionCondition, calculated: &ExecutionCondition) {
        self.names.add(name, calculated, &self.types);
    }

    /// Returns how many facts the graphs learned, which tells how the work of this analysis grows with a body.
    #[cfg(test)]
    pub(crate) fn learned_facts(&self) -> usize {
        self.graphs.lock().expect(POISONED).values().map(Graph::learned_facts).sum()
    }

    /// Returns how often the graphs calculated the range of an operation.
    #[cfg(test)]
    pub(crate) fn calculated_ranges(&self) -> usize {
        self.graphs.lock().expect(POISONED).values().map(Graph::calculated_ranges).sum()
    }

    /// Returns how often the graphs followed the links between a pair of sums.
    #[cfg(test)]
    pub(crate) fn compared_pairs(&self) -> usize {
        self.graphs.lock().expect(POISONED).values().map(Graph::compared_pairs).sum()
    }

    fn group(&self, facts: &[Fact]) -> SharedGroup {
        let mut key = facts.iter().map(fact_key).collect::<Vec<_>>();

        key.sort_unstable();

        let mut groups = self.groups.lock().expect(POISONED);

        if let Some(group) = groups.get(&key) {
            return Arc::clone(group);
        }

        let mut conditions = self.conditions.lock().expect(POISONED);

        for (condition, _) in facts {
            conditions.entry(condition.address()).or_insert_with(|| condition.clone());
        }

        Arc::clone(groups.entry(key).or_default())
    }

    /// Asks the graph of some facts.
    fn ask<T>(&self, facts: &[Fact], question: impl FnOnce(&mut Graph) -> T) -> T {
        let mut graphs = self.graphs.lock().expect(POISONED);

        let graph = graphs
            .entry(facts.first().map_or(0, fact_key))
            .or_insert_with(|| Graph::new(Arc::clone(&self.types), Arc::clone(&self.names)));

        graph.go_to(facts);

        question(graph)
    }
}

/// Tells facts apart while something keeps their conditions.
fn fact_key((condition, holds): &Fact) -> usize {
    condition.address() + usize::from(*holds)
}

const POISONED: &str = "no thread panics while it decides a condition";

/// Facts that share values with each other.
#[derive(Default)]
struct ConnectedFacts {
    /// The facts of the largest group that became a part of this one come first, so that its graph can go on.
    facts: Vec<Fact>,
    /// What the facts say together, once a question needed it.
    solved: OnceLock<SharedGroup>,
}

impl ConnectedFacts {
    fn solved(&self, cache: &FactGroups) -> MutexGuard<'_, Group> {
        self.solved.get_or_init(|| cache.group(&self.facts)).lock().expect(POISONED)
    }

    fn decide(&self, goal: &ExecutionCondition, cache: &FactGroups) -> Option<bool> {
        let mut group = self.solved(cache);

        if let Some(answer) = group.answers.get(goal) {
            return *answer;
        }

        let answer = cache.ask(&self.facts, |graph| graph.decide(goal));

        group.answers.insert(goal.clone(), answer);

        answer
    }

    fn contradicts(&self, cache: &FactGroups) -> bool {
        // A group without facts became a part of another one, or never had any.
        !self.facts.is_empty()
            && *self
                .solved(cache)
                .contradicts
                .get_or_insert_with(|| cache.ask(&self.facts, |graph| graph.contradicts()))
    }
}

/// The facts of one state. Facts without a common value say nothing about each other, so a question
/// only looks at the groups that it shares values with.
pub(crate) struct Facts {
    seen: HashSet<(usize, bool)>,
    /// The first group has no facts and answers questions about other values.
    groups: Vec<ConnectedFacts>,
    /// The group that each group became a part of, or itself.
    parents: Vec<usize>,
    owners: HashMap<u64, usize>,
    /// Groups that a question combined.
    combined: Mutex<HashMap<Vec<usize>, Arc<ConnectedFacts>>>,
}

impl Facts {
    pub(crate) fn new<'a>(facts: impl IntoIterator<Item = &'a Fact>) -> Self {
        let mut result = Self {
            seen: HashSet::new(),
            groups: vec![Default::default()],
            parents: vec![0],
            owners: HashMap::new(),
            combined: Mutex::default(),
        };

        for fact in facts {
            result.add(fact);
        }

        result
    }

    /// Adds a fact, which joins the groups that it shares values with. Returns whether it is new.
    pub(crate) fn add(&mut self, fact: &Fact) -> bool {
        let (condition, holds) = fact;

        // The groups keep the conditions, so no other condition gets their addresses.
        if !self.seen.insert((condition.address(), *holds)) {
            return false;
        }

        let mut group = self.groups.len();

        self.groups.push(Default::default());
        self.parents.push(group);

        for value in condition.values() {
            let owner = *self.owners.entry(*value).or_insert(group);
            let other = find(&mut self.parents, owner);

            if other == group {
                continue;
            }

            let (kept, emptied) = if self.groups[other].facts.len() < self.groups[group].facts.len() {
                (group, other)
            } else {
                (other, group)
            };

            let moved = std::mem::take(&mut self.groups[emptied]).facts;

            self.groups[kept].facts.extend(moved);
            self.parents[emptied] = kept;

            group = kept;
        }

        self.groups[group].facts.push(fact.clone());
        self.groups[group].solved = OnceLock::new();

        self.combined.get_mut().expect(POISONED).clear();

        true
    }

    fn owner(&self, value: u64) -> Option<usize> {
        let mut group = *self.owners.get(&value)?;

        while self.parents[group] != group {
            group = self.parents[group];
        }

        Some(group)
    }

    /// Asks the facts that share values with a question.
    fn ask<T>(&self, question: &ExecutionCondition, ask: impl FnOnce(&ConnectedFacts) -> T) -> T {
        let mut groups = question.values().iter().filter_map(|value| self.owner(*value));
        let first = groups.next().unwrap_or(0);

        if groups.clone().all(|group| group == first) {
            return ask(&self.groups[first]);
        }

        let mut groups = groups.chain([first]).collect::<Vec<_>>();

        groups.sort_unstable();
        groups.dedup();

        // The graph of the largest group only learns the facts of the others.
        groups.sort_by_key(|group| std::cmp::Reverse(self.groups[*group].facts.len()));

        let combined = Arc::clone(
            self.combined
                .lock()
                .expect(POISONED)
                .entry(groups)
                .or_insert_with_key(|groups| {
                    let facts = groups.iter().flat_map(|group| &self.groups[*group].facts).cloned().collect();

                    Arc::new(ConnectedFacts { facts, solved: OnceLock::new() })
                }),
        );

        ask(&combined)
    }

    pub(crate) fn decide(&self, goal: &ExecutionCondition, cache: &FactGroups) -> Option<bool> {
        self.ask(goal, |facts| facts.decide(goal, cache))
    }

    /// Whether a condition holds. Where the facts contradict each other every condition does, because no execution gets
    /// there.
    pub(crate) fn prove(&self, goal: &ExecutionCondition, cache: &FactGroups) -> bool {
        self.decide(goal, cache) == Some(true) || self.contradict(cache)
    }

    /// Whether the facts contradict each other, so that no execution gets here.
    pub(crate) fn contradict(&self, cache: &FactGroups) -> bool {
        self.groups.iter().any(|group| group.contradicts(cache))
    }
}

fn find(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }

    index
}
