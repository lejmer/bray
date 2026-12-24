use std::collections::HashSet;

use bray_ir::MirBlockId;
use bray_symbols::{SemanticValueStoreError, TypeData};

use super::kept::body_name;
use super::model::{Assumption, Goal, TrustedConditions};
use crate::execution_guarantees::Statement;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::inputs::BodyInput;
use crate::flow::promises::taken_routes;
use crate::flow::terms::{BodyTerms, BodyValueName};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl TrustedConditions<'_, '_> {
    /// Adds a goal at each end of the body for each trusted condition that the body's own declaration requires, unless the
    /// declaration also says that the condition doesn't hold afterwards. A caller that gets no such statement still relies
    /// on the condition after the call. Returns the position of the requirement that each goal stands for, in the same
    /// order.
    ///
    /// The conditions hold until the body ends them, and other code that ends one says so itself.
    pub(super) fn add_kept_goals(&mut self, owners: &BodyTerms<'_>) -> Result<Vec<usize>, SemanticValueStoreError> {
        let premises = self.premises;
        let mut found = Vec::new();

        // A postcondition is no code that a caller calls.
        if premises.clauses.requires.is_empty() || premises.clauses.completion.is_some() {
            return Ok(found);
        }

        let changes = self.memory_changes();
        let shared = changes.iter().flat_map(|change| &change.shared).copied().collect();
        let may_deny = self.deny_predicates();

        if changes.is_empty() && !may_deny {
            return Ok(found);
        }

        let entries = |inputs: &[BodyInput]| inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();
        let current = entries(&premises.inputs);
        let owner = entries(&BodyInput::of(premises.unit, owners, &premises.clauses));

        let stated = self.stated_afterwards(&current, &owner)?;
        let said = stated.iter().flat_map(Statement::of).collect::<Vec<_>>();

        let taken = self.taken_inputs(&owner);
        let mut kept = Vec::new();

        for (position, condition) in premises.clauses.requires.iter().enumerate() {
            for (condition, _) in self.parts_of(*condition, (&current, None), (&owner, None))? {
                if self.is_denied_by(&condition, &said) || self.speaks_of_taken(&condition, &taken) {
                    continue;
                }

                let mut claims = Vec::new();

                self.add_claims(&condition, &condition, &mut claims);

                let may_end = claims.iter().any(|claim| {
                    changes
                        .iter()
                        .any(|change| claim.ends_at(change, &shared, &[], &premises.trusted.plain))
                });

                if may_end || may_deny && self.may_be_denied(&condition) {
                    kept.push((position, Assumption { condition, claims, named_at: None }));
                }
            }
        }

        let kept = kept
            .into_iter()
            .map(|(position, assumption)| {
                let condition = assumption.condition.clone();

                let assumed = self
                    .known_assumption(&condition)
                    .unwrap_or_else(|| self.add_assumption(assumption));

                (position, condition, assumed)
            })
            .collect::<Vec<_>>();

        if !kept.is_empty() && !premises.clauses.vouched.is_empty() {
            self.untaken = self.untaken_edges();
        }

        for block in premises.facts.order() {
            let location = BodyLocation::Terminator(*block);

            if !premises.ends_at(location) {
                continue;
            }

            for (position, condition, assumed) in &kept {
                self.goals.push(Goal {
                    location,
                    required: vec![condition.clone()],
                    evidence: Vec::new(),
                    value: None,
                    assumed: Some(*assumed),
                });

                found.push(*position);
            }
        }

        Ok(found)
    }

    /// Returns the edges that a cleanup takes only when the end of a value fails, where none of those ends can fail.
    fn untaken_edges(&self) -> HashSet<(MirBlockId, MirBlockId)> {
        let premises = self.premises;
        let mut untaken = HashSet::new();

        for (block, taken) in taken_routes(premises.unit, premises.terms, &premises.trusted.reporting_ends) {
            let mut targets = HashSet::new();

            taken.for_each_successor(|target| {
                targets.insert(target);
            });

            premises.block(block).terminator().kind().for_each_successor(|target| {
                if !targets.contains(&target) {
                    untaken.insert((block, target));
                }
            });
        }

        untaken
    }

    /// Returns the names of the inputs that the body takes over, so that no caller has them after the call. `inputs` has
    /// all inputs.
    fn taken_inputs(&self, inputs: &[ExecutionCondition]) -> Vec<BodyValueName> {
        let constants = self.premises.constants;

        inputs
            .iter()
            .zip(self.premises.clauses.inputs)
            .filter(|(input, ty)| {
                !matches!(constants.type_data(**ty), TypeData::Borrow { .. }) && !self.is_copyable(input)
            })
            .filter_map(|(input, _)| body_name(input))
            .collect()
    }

    /// Whether a condition says something about one of these values itself, and not only about what it contains, such as a
    /// pointer or a borrow that leads to what others have.
    fn speaks_of_taken(&self, condition: &ExecutionCondition, taken: &[BodyValueName]) -> bool {
        let mut value = condition;
        let mut path = Vec::new();

        while let ExecutionConditionKind::Projection(part, whole) = value.kind() {
            path.push(*part);
            value = whole;
        }

        path.reverse();

        match value.kind() {
            ExecutionConditionKind::BodyOwner(name, ty) => {
                taken.contains(name) && self.owns_part(*ty, &path) == Some(true)
            }
            _ => value.children().any(|part| self.speaks_of_taken(part, taken)),
        }
    }

    /// Returns what the declaration says about trusted conditions wherever the body completes.
    fn stated_afterwards(
        &self,
        current: &[ExecutionCondition],
        owner: &[ExecutionCondition],
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let clauses = &self.premises.clauses;
        let promised = clauses.ensures.iter().filter_map(|promise| promise.condition);

        // Which predicates a promise denies doesn't depend on the result, which comes last.
        let with_result = |inputs: &[ExecutionCondition]| [inputs, &[ExecutionCondition::unknown()]].concat();

        let (current, owner) = (with_result(current), with_result(owner));

        let mut stated = Vec::new();

        for condition in promised.chain(clauses.vouched.iter().copied()) {
            let parts = self.parts_of(condition, (&current, Some(&current)), (&owner, Some(&owner)))?;

            stated.extend(parts.into_iter().map(|(condition, _)| condition));
        }

        Ok(stated)
    }
}
