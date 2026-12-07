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

/// The facts of one state. Facts without a common value say nothing about each other, so a question
/// only looks at the groups that it shares values with.
pub(crate) struct Facts {
    groups: Vec<(Vec<Fact>, OnceLock<SharedGroup>)>,
    owners: HashMap<u64, usize>,
    /// Groups that a question combined.
    combined: Mutex<HashMap<Vec<usize>, SharedGroup>>,
}

impl Facts {
    pub(crate) fn new<'a>(facts: impl Iterator<Item = &'a Fact>) -> Self {
        // The groups keep the conditions, which share their operands.
        let mut seen = HashSet::new();

        let facts = facts
            .filter(|(condition, holds)| seen.insert((condition.address(), *holds)))
            .cloned()
            .collect::<Vec<_>>();

        let mut owners = HashMap::<u64, usize>::new();
        let mut parents = (0..facts.len()).collect::<Vec<_>>();

        for (index, (condition, _)) in facts.iter().enumerate() {
            for value in condition.values() {
                let other = find(&mut parents, *owners.entry(*value).or_insert(index));
                let own = find(&mut parents, index);

                parents[own.max(other)] = own.min(other);
            }
        }

        // The first group has no facts. It answers questions about other values.
        let mut groups = vec![(Vec::new(), OnceLock::new())];
        let mut positions = HashMap::new();

        for (index, fact) in facts.into_iter().enumerate() {
            let group = *positions.entry(find(&mut parents, index)).or_insert_with(|| {
                groups.push((Vec::new(), OnceLock::new()));

                groups.len() - 1
            });

            groups[group].0.push(fact);
        }

        for owner in owners.values_mut() {
            *owner = positions[&find(&mut parents, *owner)];
        }

        Self { groups, owners, combined: Mutex::default() }
    }

    fn group(&self, index: usize, cache: &FactGroups) -> &SharedGroup {
        let (facts, group) = &self.groups[index];

        group.get_or_init(|| cache.group(facts.clone()))
    }

    fn group_of(&self, question: &ExecutionCondition, cache: &FactGroups) -> SharedGroup {
        let mut groups = question.values().iter().filter_map(|value| self.owners.get(value).copied());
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

        let group = cache.group(groups.iter().flat_map(|group| &self.groups[*group].0).cloned().collect());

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
