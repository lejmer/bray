//! Copies of values that carry trusted guarantees.

use std::sync::Arc;

use bray_ir::{MirOperand, MirOperationKind};
use bray_symbols::TypeData;

use super::carriers::part_within;
use super::collect::without_trusted;
use super::flow::EvidenceFlow;
use super::model::{FoundEvidence, TrustedConditions};
use crate::body::accesses::source;
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseIndex;
use crate::body::obligations::CopiedWitness;
use crate::body::terms::BodyTerms;
use crate::{ExecutionCondition, ExecutionConditionKind};

impl TrustedConditions<'_, '_> {
    /// Finds the copies of values that carry trusted guarantees while the guarantees stand. No copy contract says how a
    /// copy would share them, so the copy is rejected. Guarantees about raw memory follow the memory instead of the value,
    /// and what a type requires holds for every value of it, so neither makes a value a witness.
    pub(super) fn copied_witnesses(
        &self,
        found: &FoundEvidence,
        flow: &EvidenceFlow<'_, '_>,
        owners: &BodyTerms<'_>,
    ) -> Vec<CopiedWitness> {
        let unit = self.premises.unit;
        let mut copied = Vec::new();

        for block in self.premises.facts.order() {
            let copies_value = |operand: &MirOperand| match operand {
                MirOperand::Copy(_) => {
                    let ty = unit.operand_type(operand).expect("a copied place belongs to its body");

                    !matches!(self.premises.constants.type_data(ty), TypeData::Borrow { .. })
                }
                _ => false,
            };

            let copies = self.premises.block(*block).operations().iter().any(|id| {
                let mut copies = false;

                self.premises.operation(*id).kind().for_each_operand(|operand| copies |= copies_value(operand));

                copies
            });

            if !copies {
                continue;
            }

            let mut standing = Vec::new();

            found.standing.replay(flow, unit, *block, |_, state| standing.push(state.clone()));

            let mut standing = standing.into_iter();

            owners.visit_block(*block, |location, terms| {
                let standing = standing.next().expect("both visits go through the same locations");

                let (BodyLocation::Operation(id), Some(standing)) = (location, standing) else {
                    return;
                };

                let kind = self.premises.operation(id).kind();

                if matches!(kind, MirOperationKind::Cleanup { .. }) {
                    return;
                }

                let mut guarantee = None;

                kind.for_each_operand(|operand| {
                    let MirOperand::Copy(place) = operand else {
                        return;
                    };

                    if guarantee.is_some() || !copies_value(operand) {
                        return;
                    }

                    let value = terms.place(place);

                    guarantee = standing.evidence.iter().find_map(|(evidence, names)| {
                        let evidence = &self.evidence[evidence.index()];

                        let is_witness = evidence.by_type.is_none() && !self.speaks_of_memory(&evidence.condition);
                        let names = names.as_deref().unwrap_or_default();

                        // Without carriers, the evidence speaks of the values that its predicates take.
                        let is_copied = if names.is_empty() {
                            let mut subjects = Vec::new();

                            add_subjects(&evidence.condition, &mut subjects);

                            subjects.iter().any(|subject| part_within(&value, subject).is_some())
                        } else {
                            names.iter().any(|name| part_within(&value, name).is_some())
                        };

                        if !is_witness || !is_copied {
                            return None;
                        }

                        // Evidence that holds on this path without its trusted part carries nothing here.
                        let mut facts = self.premises.at(&self.known, location);
                        let is_vacuous = self.premises.decide(&mut facts, &without_trusted(&evidence.condition)) == Some(true);

                        (!is_vacuous).then(|| evidence.condition.clone())
                    });
                });

                if let Some(guarantee) = guarantee {
                    copied.push(CopiedWitness {
                        source: source(unit, location),
                        guarantee,
                    });
                }
            });
        }

        copied
    }
}

/// Adds the values that the trusted predicates of a condition speak of, by the names that the values have.
fn add_subjects(condition: &ExecutionCondition, into: &mut Vec<ExecutionCondition>) {
    match condition.kind() {
        ExecutionConditionKind::Trusted(claimed) => {
            if let ExecutionConditionKind::Predicate(_, _, arguments) = claimed.kind() {
                into.extend(arguments.iter().map(as_value));
            }
        }
        _ => condition.children().for_each(|part| add_subjects(part, into)),
    }
}

/// Returns a value by its name instead of by its owner, without the borrow that leads to it.
fn as_value(term: &ExecutionCondition) -> ExecutionCondition {
    match term.kind() {
        ExecutionConditionKind::Borrowed(value) => as_value(value),
        ExecutionConditionKind::BodyOwner(name, ty) => ExecutionCondition::new(ExecutionConditionKind::BodyValue(*name, *ty)),
        ExecutionConditionKind::Projection(part, whole) => {
            ExecutionCondition::new(ExecutionConditionKind::Projection(*part, Arc::new(as_value(whole))))
        }
        _ => term.clone(),
    }
}
