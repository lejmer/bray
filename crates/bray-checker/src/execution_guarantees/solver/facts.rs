use std::sync::{Arc, Mutex, OnceLock};

use hashbrown::{HashMap, HashSet};

use super::super::ExecutionCondition;
use super::graph::Graph;
use super::range::Range;
use super::types::ValueTypes;

type Fact = (ExecutionCondition, bool);

/// Facts that share values, with the answers they gave so far.
struct Group {
    graph: Graph,
    answers: HashMap<ExecutionCondition, Option<bool>>,
    ranges: HashMap<ExecutionCondition, Option<Range>>,
}

/// A group that the states with the same facts share and extend.
type SharedGroup = Arc<Mutex<Group>>;

/// The groups of one analysis. Most states only differ in a few of them.
#[derive(Default)]
pub(crate) struct FactGroups {
    types: Arc<ValueTypes>,
    groups: Mutex<HashMap<Vec<usize>, SharedGroup>>,
}

impl FactGroups {
    pub(crate) fn new(types: Arc<ValueTypes>) -> Self {
        Self { types, groups: Mutex::default() }
    }

    pub(crate) fn types(&self) -> Arc<ValueTypes> {
        Arc::clone(&self.types)
    }

    fn group(&self, facts: Vec<Fact>) -> SharedGroup {
        // The group keeps its conditions, so no other condition gets their addresses.
        let mut key = facts
            .iter()
            .map(|(condition, holds)| condition.address() + usize::from(*holds))
            .collect::<Vec<_>>();

        key.sort_unstable();

        if let Some(group) = self.groups.lock().expect(POISONED).get(&key) {
            return Arc::clone(group);
        }

        let graph = Graph::new(facts, Arc::clone(&self.types));

        let group = Arc::new(Mutex::new(Group {
            graph,
            answers: HashMap::new(),
            ranges: HashMap::new(),
        }));

        Arc::clone(self.groups.lock().expect(POISONED).entry(key).or_insert(group))
    }
}

const POISONED: &str = "no thread panics while it decides a condition";

/// Facts that share values with each other.
#[derive(Default)]
struct ConnectedFacts {
    /// Each fact with the position at which it was added.
    facts: Vec<(usize, Fact)>,
    /// What the facts say together, once a question needed it.
    solved: OnceLock<SharedGroup>,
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
    combined: Mutex<HashMap<Vec<usize>, SharedGroup>>,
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

        self.groups[group].facts.push((self.seen.len(), fact.clone()));
        self.groups[group].solved = OnceLock::new();

        self.combined.get_mut().expect(POISONED).clear();

        true
    }

    fn group(&self, index: usize, cache: &FactGroups) -> &SharedGroup {
        self.groups[index].solved.get_or_init(|| cache.group(self.ordered(&[index])))
    }

    /// The facts of some groups in the order in which they were added.
    fn ordered(&self, groups: &[usize]) -> Vec<Fact> {
        let mut facts = groups.iter().flat_map(|group| &self.groups[*group].facts).collect::<Vec<_>>();

        facts.sort_unstable_by_key(|(position, _)| *position);

        facts.into_iter().map(|(_, fact)| fact.clone()).collect()
    }

    fn owner(&self, value: u64) -> Option<usize> {
        let mut group = *self.owners.get(&value)?;

        while self.parents[group] != group {
            group = self.parents[group];
        }

        Some(group)
    }

    fn group_of(&self, question: &ExecutionCondition, cache: &FactGroups) -> SharedGroup {
        let mut groups = question.values().iter().filter_map(|value| self.owner(*value));
        let first = groups.next().unwrap_or(0);

        if groups.clone().all(|group| group == first) {
            return Arc::clone(self.group(first, cache));
        }

        let mut groups = groups.chain([first]).collect::<Vec<_>>();

        groups.sort_unstable();
        groups.dedup();

        let mut combined = self.combined.lock().expect(POISONED);

        if let Some(group) = combined.get(&groups) {
            return Arc::clone(group);
        }

        let group = cache.group(self.ordered(&groups));

        combined.insert(groups, Arc::clone(&group));

        group
    }

    /// The integers that a value can be, or nothing when the facts contradict each other.
    pub(crate) fn range(&self, value: &ExecutionCondition, cache: &FactGroups) -> Option<Range> {
        let group = self.group_of(value, cache);
        let mut group = group.lock().expect(POISONED);

        if let Some(range) = group.ranges.get(value) {
            return range.clone();
        }

        let range = group.graph.range(value);

        group.ranges.insert(value.clone(), range.clone());

        range
    }

    pub(crate) fn decide(&self, goal: &ExecutionCondition, cache: &FactGroups) -> Option<bool> {
        let group = self.group_of(goal, cache);
        let mut group = group.lock().expect(POISONED);

        if let Some(answer) = group.answers.get(goal) {
            return *answer;
        }

        let answer = group.graph.decide(goal);

        group.answers.insert(goal.clone(), answer);

        answer
    }

    /// Whether a condition holds. Where the facts contradict each other every condition does, because no execution gets
    /// there.
    pub(crate) fn prove(&self, goal: &ExecutionCondition, cache: &FactGroups) -> bool {
        self.decide(goal, cache) == Some(true) || self.contradict(cache)
    }

    /// Every condition that the facts mention and decide.
    pub(crate) fn known(&self, cache: &FactGroups) -> std::collections::BTreeSet<Fact> {
        (0..self.groups.len())
            .flat_map(|group| {
                let group = self.group(group, cache).lock().expect(POISONED);

                group
                    .graph
                    .known()
                    .map(|(condition, holds)| (condition.clone(), holds))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Whether the facts contradict each other, so that no execution gets here.
    pub(crate) fn contradict(&self, cache: &FactGroups) -> bool {
        (0..self.groups.len()).any(|group| self.group(group, cache).lock().expect(POISONED).graph.contradicts())
    }
}

fn find(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }

    index
}
