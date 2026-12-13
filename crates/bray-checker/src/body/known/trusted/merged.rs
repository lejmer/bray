use std::collections::BTreeSet;

use bray_bound_tree::BoundOperator;
use bray_ir::MirBlockId;

use super::model::{Available, Definition, EvidenceFlow, EvidenceId};
use crate::body::known::merges::replace;
use crate::{ExecutionCondition, ExecutionConditionKind};

impl EvidenceFlow<'_, '_> {
    /// Adds the conditions that evidence has to show on the paths into merges, so that what the calls require holds for
    /// the merged values.
    pub(super) fn add_merged(&mut self) {
        let required = self
            .goals
            .values()
            .flatten()
            .map(|goal| goal.required.clone())
            .collect::<Vec<_>>();

        for condition in required {
            self.add_merged_condition(&condition, &mut Vec::new());
        }
    }

    /// Adds what has to hold on each path into the last merge that gives a value in a condition its name. The merges in
    /// `later` need the condition themselves.
    fn add_merged_condition(&mut self, condition: &ExecutionCondition, later: &mut Vec<MirBlockId>) {
        if let ExecutionConditionKind::Operation(BoundOperator::LogicalAnd, parts) = condition.kind() {
            parts.iter().for_each(|part| self.add_merged_condition(part, later));

            return;
        }

        let Some(block) = self.last_merge(condition).filter(|block| !later.contains(block)) else {
            return;
        };

        let Some(edges) = self.origins.merge(block) else {
            return;
        };

        let incoming = edges
            .iter()
            .map(|(from, values)| {
                let value = |term: &ExecutionCondition| {
                    values.iter().find(|(name, _)| name == term).map(|(_, value)| value.clone())
                };

                (*from, replace(condition, &value))
            })
            .collect::<Vec<_>>();

        let &[id] = self.add_evidence(condition).as_slice() else {
            return;
        };

        if incoming.iter().any(|(from, _)| {
            self.merged
                .get(&(*from, block))
                .is_some_and(|merged| merged.iter().any(|(known, _)| *known == id))
        }) {
            return;
        }

        for (from, condition) in &incoming {
            let merged = self.merged.entry((*from, block)).or_default();

            match merged.iter_mut().find(|(known, _)| *known == id) {
                Some((_, conditions)) => conditions.push(condition.clone()),
                None => merged.push((id, vec![condition.clone()])),
            }
        }

        later.push(block);

        for (_, condition) in &incoming {
            self.add_merged_condition(condition, later);
        }

        later.pop();
    }

    /// Returns the last merge that gives a value in a condition its name, when the other values exist there.
    fn last_merge(&self, condition: &ExecutionCondition) -> Option<MirBlockId> {
        let mut definitions = BTreeSet::new();

        self.add_definitions(condition, &mut definitions);

        let block = |definition: &Definition| match definition {
            Definition::At(location) => self.premises.facts.block(*location),
            Definition::StartOf(block) => *block,
        };

        // The definitions of the values that exist at one point dominate each other in some order.
        let last = definitions.iter().max_by_key(|definition| {
            (
                self.premises.facts.position(block(definition)),
                matches!(definition, Definition::At(_)),
            )
        })?;

        match last {
            Definition::StartOf(block) => Some(*block),
            Definition::At(_) => None,
        }
    }

    /// Returns the conditions about merged values that hold once an edge is taken.
    pub(super) fn merged_after(&self, available: &Available, from: MirBlockId, to: MirBlockId) -> Vec<EvidenceId> {
        let Some(merged) = self.merged.get(&(from, to)) else {
            return Vec::new();
        };

        let mut facts = None;

        let mut holds = |condition: &ExecutionCondition| {
            self.is_available(condition, available)
                || !condition.contains_unknown() && available.evidence.iter().next().is_some() && {
                    let facts = facts.get_or_insert_with(|| {
                        let mut facts = self.premises.after_edge(self.known, from, to);

                        self.add_to(&mut facts, available);

                        facts
                    });

                    self.proves(facts, available, condition)
                }
        };

        merged
            .iter()
            .filter(|(_, conditions)| conditions.iter().all(&mut holds))
            .map(|(id, _)| *id)
            .collect()
    }
}
