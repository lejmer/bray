use std::collections::BTreeSet;

use bray_ir::{MirBlockId, MirOperationId};
use hashbrown::HashMap;

use super::flow::EvidenceFlow;
use super::model::{Assumptions, EvidenceId, FoundEvidence, TrustedConditions, TrustedFact};
use crate::ExecutionCondition;
use crate::body::dataflow::{BodyLocation, solve_forward};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::block_index;
use crate::body::known::find::{BlockFacts, OperationFacts};
use crate::body::known::paths::{on_paths, took_path};

impl TrustedConditions<'_, '_> {
    /// Finds the evidence at every point of the body.
    pub(super) fn find_evidence(&self, assumptions: &Assumptions) -> FoundEvidence {
        let blocks = self.find_facts(assumptions);

        let mut mentioned = blocks
            .iter()
            .map(|_| DenseSet::empty(self.evidence.len()))
            .collect::<Box<[_]>>();

        for block in self.premises.facts.order() {
            let mentioned = &mut mentioned[block_index(*block)];

            self.premises.visit_start_facts(&blocks, *block, &mut |fact: &TrustedFact| {
                fact.evidence.into_iter().for_each(|id| mentioned.insert(id));
            });
        }

        let flow = EvidenceFlow {
            conditions: self,
            assumptions,
            mentioned: &mentioned,
        };

        let standing = solve_forward(self.premises.unit, self.premises.facts, &flow);

        FoundEvidence { blocks, mentioned, standing }
    }

    /// Finds what the trusted conditions that each place establishes say where they stand.
    fn find_facts(&self, assumptions: &Assumptions) -> Box<[BlockFacts<TrustedFact>]> {
        let premises = self.premises;

        let mut blocks = premises
            .unit
            .blocks()
            .iter()
            .map(|_| BlockFacts::default())
            .collect::<Box<[_]>>();

        let mut paths = self.known.paths;

        for block in premises.facts.order() {
            let mut start = if *block == premises.unit.entry() {
                self.facts_of(&self.entry).collect()
            } else if premises.facts.entry_count(*block) > 1 && !premises.starts_loop(*block) {
                self.met_evidence(&blocks, *block, &mut paths)
            } else {
                Vec::new()
            };

            let kept = assumptions.kept.get(block);

            start.extend(kept.into_iter().flat_map(|kept| self.facts_of(kept)));

            let operations = premises
                .block(*block)
                .operations()
                .iter()
                .filter_map(|operation| self.operation_facts(*operation, assumptions))
                .collect();

            blocks[block_index(*block)] = BlockFacts { start, operations };
        }

        blocks
    }

    fn facts_of<'a>(&'a self, evidence: &'a [EvidenceId]) -> impl Iterator<Item = TrustedFact> + 'a {
        evidence.iter().map(|id| TrustedFact {
            evidence: Some(*id),
            condition: self.evidence[id.index()].condition.clone(),
        })
    }

    fn operation_facts(
        &self,
        operation: MirOperationId,
        assumptions: &Assumptions,
    ) -> Option<OperationFacts<TrustedFact>> {
        let started = self
            .required
            .get(&operation)
            .into_iter()
            .flatten()
            .filter(|goal| assumptions.goals.contains(goal))
            .flat_map(|goal| self.facts_of(&self.goals[*goal].evidence))
            .collect::<Vec<_>>();

        let completed = self
            .steps
            .get(&BodyLocation::Operation(operation))
            .into_iter()
            .flat_map(|step| self.facts_of(&step.completed))
            .collect::<Vec<_>>();

        (!started.is_empty() || !completed.is_empty()).then_some(OperationFacts { operation, started, completed })
    }

    /// Returns what the evidence says where paths meet. What only some of the paths establish holds under the condition
    /// that execution took one of those, and only for a value that the evidence can follow from there.
    fn met_evidence(&self, blocks: &[BlockFacts<TrustedFact>], block: MirBlockId, paths: &mut u32) -> Vec<TrustedFact> {
        let Some(edges) = self.edges.get(&block) else {
            return Vec::new();
        };

        let dominator = self.premises.dominator(block);
        let has_owners = self.evidence.iter().any(|evidence| evidence.condition.names_owner());
        let mut positions = HashMap::<TrustedFact, usize>::new();
        let mut held = Vec::<(TrustedFact, Vec<u32>)>::new();

        for (path, (from, values)) in (0..).zip(edges) {
            let mut facts = Vec::new();

            self.premises.add_facts_since(blocks, dominator, *from, block, &mut facts);

            // The ordinary facts already say what the values contain.
            let owners = values
                .iter()
                .filter(|(name, value)| has_owners && name.names_owner() && !value.contains_unknown())
                .map(|(name, value)| TrustedFact {
                    evidence: None,
                    condition: ExecutionCondition::value_alias(name.clone(), value.clone()),
                });

            facts.extend(owners);

            for fact in facts {
                let index = *positions.entry(fact).or_insert_with_key(|fact| {
                    held.push((fact.clone(), Vec::new()));

                    held.len() - 1
                });

                if held[index].1.last() != Some(&path) {
                    held[index].1.push(path);
                }
            }
        }

        let mut established = HashMap::<&ExecutionCondition, BTreeSet<u32>>::new();

        for (fact, paths) in &held {
            established.entry(&fact.condition).or_default().extend(paths);
        }

        let is_kept = |fact: &TrustedFact| {
            fact.evidence.is_none_or(|id| {
                let evidence = &self.evidence[id.index()];

                !evidence.carriers.is_empty()
                    || evidence.condition.names_owner()
                    || established[&fact.condition].len() == edges.len()
            })
        };

        let count = u32::try_from(edges.len()).expect("the edges into a block fit in u32");
        let known = self.known.first_paths.get(&block).copied();
        let first = known.unwrap_or(*paths);
        let mut is_guarded = false;

        let mut facts = held
            .iter()
            .filter(|(fact, _)| is_kept(fact))
            .map(|(fact, paths)| {
                if paths.len() == edges.len() {
                    return fact.clone();
                }

                is_guarded = true;

                TrustedFact {
                    evidence: fact.evidence,
                    condition: on_paths(first, paths.iter().copied(), fact.condition.clone()),
                }
            })
            .collect::<Vec<_>>();

        if is_guarded && known.is_none() {
            *paths += count;

            facts.push(TrustedFact {
                evidence: None,
                condition: took_path(first, 0..count),
            });
        }

        facts
    }
}
