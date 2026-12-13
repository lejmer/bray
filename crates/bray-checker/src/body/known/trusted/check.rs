use std::collections::BTreeSet;

use bray_bound_tree::BoundSourceAnchor;
use bray_ir::MirBlockId;
use bray_symbols::SemanticValueStoreError;

use super::flow::EvidenceFlow;
use super::model::{Assumptions, EvidenceId, FoundEvidence, Goal, Standing, TrustedConditions};
use super::proof::add_trusted_parts;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::dataflow::{BodyLocation, ForwardAnalysis};
use crate::body::dense::DenseIndex;
use crate::body::known::find::{BodyPremises, KnownFacts};
use crate::body::obligations::UnprovenRequirement;

impl BodyPremises<'_> {
    /// Returns the trusted requirements of the body's calls that no evidence establishes.
    ///
    /// Evidence comes from the body's own `requires` and from what its calls promise. Only evidence proves a trusted
    /// condition, and it ends where an operation can change what it speaks of or where the value that carries it is
    /// gone. An acknowledgement doesn't establish anything, so it makes no difference here.
    pub(in crate::body) fn unproven_trusted_requirements(
        &self,
        known: &KnownFacts,
    ) -> Result<Vec<UnprovenRequirement>, SemanticValueStoreError> {
        let mut conditions = TrustedConditions::find(self, known)?;
        let mut assumptions = Assumptions::default();
        let mut found = conditions.find_evidence(&assumptions);
        let mut unproven = conditions.unproven(&found, &assumptions, 0..conditions.goals.len());

        if !unproven.is_empty() {
            (found, assumptions) = conditions.find_with_merges(found, &unproven);
            unproven = conditions.unproven(&found, &assumptions, unproven);
        }

        let mut reported = unproven.clone();

        // A call that needs what an earlier one lacked already says nothing new.
        if unproven.len() > 1 {
            let assumptions = Assumptions {
                kept: assumptions.kept.clone(),
                goals: unproven.iter().copied().collect(),
            };

            let found = conditions.find_evidence(&assumptions);

            reported = conditions.unproven(&found, &assumptions, unproven);
        }

        let flow = found.flow(&conditions, &assumptions);

        Ok(reported
            .into_iter()
            .map(|goal| {
                let goal = &conditions.goals[goal];

                UnprovenRequirement {
                    evidence_ends: flow.evidence_ends(&found, goal),
                    ..goal.requirement.clone()
                }
            })
            .collect())
    }
}

impl EvidenceFlow<'_, '_> {
    /// Returns the source of the operations that ended evidence for a requirement before its call.
    fn evidence_ends(&self, found: &FoundEvidence, goal: &Goal) -> Vec<BoundSourceAnchor> {
        let TrustedConditions { premises, evidence, .. } = self.conditions;
        let mut required = Vec::new();

        for condition in &goal.required {
            add_trusted_parts(condition, &mut required);
        }

        let shows = |part: &ExecutionCondition| {
            required.iter().any(
                |required| match (self.conditions.counted(part), self.conditions.counted(required)) {
                    (Some((claim, [start, _])), Some((goal, [pointer, _]))) => claim == goal && start == pointer,
                    _ => part == *required,
                },
            )
        };

        let matching = (0..evidence.len())
            .map(EvidenceId::from_index)
            .filter(|id| {
                let mut parts = Vec::new();

                add_trusted_parts(&evidence[id.index()].condition, &mut parts);

                parts.into_iter().any(shows)
            })
            .collect::<Vec<_>>();

        if matching.is_empty() {
            return Vec::new();
        }

        let call = BodyLocation::Operation(goal.requirement.operation);
        let block = premises.facts.block(call);
        let mut ends = BTreeSet::new();

        for from in premises.facts.order() {
            let leads_back = self.leads_to(*from, block);

            if !leads_back && *from != block {
                continue;
            }

            let mut is_before = true;

            found.standing.replay(self, premises.unit, *from, |location, standing| {
                is_before &= *from != block || location != call;

                if !is_before && !leads_back {
                    return;
                }

                let mut after = standing.clone();

                match location {
                    BodyLocation::Operation(id) => {
                        let standing = after.as_mut().expect("an ordered block is reachable");

                        self.run(standing, id);

                        // The end of a scope explains itself, so it isn't reported.
                        if !self.conditions.ended_after.contains_key(&id) {
                            self.check_carriers(standing, self.conditions.held.after.get(&id));
                        }
                    }
                    BodyLocation::Terminator(block) => {
                        self.apply_terminator(&mut after, block, premises.block(block).terminator().kind());
                    }
                }

                let stands = |state: &Option<Standing>, id| {
                    let evidence = state.as_ref().and_then(|standing| standing.evidence.get(id));

                    evidence.is_some_and(Option::is_some)
                };

                if matching.iter().any(|id| stands(standing, id) && !stands(&after, id)) {
                    ends.insert(location);
                }
            });
        }

        ends.into_iter()
            .filter_map(|location| source(premises.unit, location))
            .collect()
    }

    /// Whether a path leads from the end of a block to the start of another.
    fn leads_to(&self, from: MirBlockId, to: MirBlockId) -> bool {
        let mut pending = vec![to];
        let mut seen = BTreeSet::new();

        while let Some(block) = pending.pop() {
            for before in self.conditions.premises.facts.predecessors(block) {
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
