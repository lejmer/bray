use std::collections::BTreeSet;

use bray_bound_tree::BoundSourceAnchor;
use bray_ir::MirBlockId;
use bray_symbols::SemanticValueStoreError;

use super::model::{Available, EvidenceFlow, EvidenceId, Goal};
use super::proof::add_trusted_parts;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::dataflow::{BodyLocation, ForwardResults, solve_forward};
use crate::body::dense::DenseIndex;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::obligations::UnprovenRequirement;

impl BodyPremises<'_> {
    /// Returns the trusted requirements of the body's calls that no evidence establishes.
    ///
    /// Evidence comes from the body's own `requires` and from what its calls require and promise. Only evidence proves a
    /// trusted condition, and it ends where an operation can change what it speaks of. An acknowledgement doesn't
    /// establish anything, so it makes no difference here.
    pub(in crate::body) fn unproven_trusted_requirements(
        &self,
        known: &KnownFacts,
    ) -> Result<Vec<UnprovenRequirement>, SemanticValueStoreError> {
        let flow = EvidenceFlow::find(self, known)?;
        let results = solve_forward(self.unit, self.facts, &flow);
        let mut unproven = Vec::new();

        for block in self.facts.order() {
            results.replay(&flow, self.unit, *block, |location, available| {
                let BodyLocation::Operation(operation) = location else {
                    return;
                };

                let Some(goals) = flow.goals.get(&operation) else {
                    return;
                };

                let available = available.as_ref().expect("an ordered block is reachable");

                // A requirement is often evidence word for word, and then needs no proof.
                let mut open = goals
                    .iter()
                    .filter(|goal| !flow.is_available(&goal.required, available))
                    .peekable();

                if open.peek().is_none() {
                    return;
                }

                let mut facts = self.at(known, location);

                flow.add_to(&mut facts, available);

                unproven.extend(open.filter(|goal| !flow.proves(&mut facts, available, &goal.required)));
            });
        }

        Ok(unproven
            .into_iter()
            .map(|goal| UnprovenRequirement {
                evidence_ends: flow.evidence_ends(&results, goal),
                ..goal.requirement.clone()
            })
            .collect())
    }
}

impl EvidenceFlow<'_, '_> {
    /// Returns the source of the operations that ended evidence for a requirement before its call.
    fn evidence_ends(&self, results: &ForwardResults<Option<Available>>, goal: &Goal) -> Vec<BoundSourceAnchor> {
        let mut required = Vec::new();

        add_trusted_parts(&goal.required, &mut required);

        let shows = |part: &ExecutionCondition| {
            required
                .iter()
                .any(|required| match (self.counted(part), self.counted(required)) {
                    (Some((claim, [start, _])), Some((goal, [pointer, _]))) => claim == goal && start == pointer,
                    _ => part == *required,
                })
        };

        let matching = (0..self.evidence.len())
            .map(EvidenceId::from_index)
            .filter(|id| {
                let mut parts = Vec::new();

                add_trusted_parts(&self.evidence[id.index()].condition, &mut parts);

                parts.into_iter().any(shows)
            })
            .collect::<Vec<_>>();

        if matching.is_empty() {
            return Vec::new();
        }

        let call = BodyLocation::Operation(goal.requirement.operation);
        let block = self.premises.facts.block(call);
        let mut ends = BTreeSet::new();

        for from in self.premises.facts.order() {
            let leads_back = self.leads_to(*from, block);

            if !leads_back && *from != block {
                continue;
            }

            let mut is_before = true;

            results.replay(self, self.premises.unit, *from, |location, available| {
                is_before &= *from != block || location != call;

                let Some(available) = available.as_ref().filter(|_| is_before || leads_back) else {
                    return;
                };

                let mut after = available.clone();

                self.start(&mut after, location);

                if matching
                    .iter()
                    .any(|id| available.evidence.contains(*id) && !after.evidence.contains(*id))
                {
                    ends.insert(location);
                }
            });
        }

        ends.into_iter()
            .filter_map(|location| source(self.premises.unit, location))
            .collect()
    }

    /// Whether a path leads from the end of a block to the start of another.
    fn leads_to(&self, from: MirBlockId, to: MirBlockId) -> bool {
        let mut pending = vec![to];
        let mut seen = BTreeSet::new();

        while let Some(block) = pending.pop() {
            for before in self.premises.facts.predecessors(block) {
                if *before == from {
                    return true;
                }

                if seen.insert(*before) {
                    pending.push(*before);
                }
            }
        }

        false
    }
}
