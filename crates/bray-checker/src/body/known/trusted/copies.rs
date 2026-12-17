//! Copies of values that carry trusted guarantees.

use std::sync::Arc;

use bray_ir::{MirAggregateKind, MirOperand, MirOperationId, MirOperationKind, MirStorageKind};
use bray_symbols::TypeData;

use super::carriers::part_within;
use super::collect::with_trusted;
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
    /// copy would share them, so the copy is rejected. The language's own predicates speak of the storage that they name
    /// instead of the value, and what a type requires holds for every value of it, so neither makes a value a witness.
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

                    // A number is the same value in every copy, so what a predicate says of it holds for the copy.
                    !matches!(self.premises.constants.type_data(ty), TypeData::Borrow { .. })
                        && !self.premises.groups.types().scalars.contains_key(&ty)
                }
                _ => false,
            };

            let copies = self.premises.block(*block).operations().iter().any(|id| {
                let mut copies = self.repeated_element(*id).is_some();

                self.premises
                    .operation(*id)
                    .kind()
                    .for_each_operand(|operand| copies |= copies_value(operand));

                copies
            });

            if !copies {
                continue;
            }

            let mut standing = Vec::new();

            found
                .standing
                .replay(flow, unit, *block, |_, state| standing.push(state.clone()));

            let mut standing = standing.into_iter();

            owners.visit_block(*block, |location, terms| {
                let standing = standing.next().expect("both visits go through the same locations");

                let (BodyLocation::Operation(id), Some(standing)) = (location, standing) else {
                    return;
                };

                let kind = self.premises.operation(id).kind();

                // A call gets its arguments for its own run, and its declaration says what it keeps of them. So does a
                // temporary that only hands a value on.
                let is_handed_on = match kind {
                    MirOperationKind::Cleanup { .. } | MirOperationKind::Call(_) => true,
                    MirOperationKind::Store { destination, .. } => matches!(
                        unit.storage(destination.storage()).map(|storage| storage.kind()),
                        Some(MirStorageKind::Temporary)
                    ),
                    _ => false,
                };

                if is_handed_on {
                    return;
                }

                let mut copied_values = Vec::new();

                kind.for_each_operand(|operand| {
                    if let MirOperand::Copy(place) = operand
                        && copies_value(operand)
                    {
                        copied_values.push(terms.place(place));
                    }
                });

                if let Some(element) = self.repeated_element(id) {
                    copied_values.push(terms.operand(element));
                }

                let guarantee = copied_values.iter().find_map(|value| {
                    standing.evidence.iter().find_map(|(id, names)| {
                        let evidence = &self.evidence[id.index()];

                        let is_witness =
                            evidence.by_type.is_none() && !self.speaks_only_of_built_ins(&evidence.condition);

                        let names = names.as_deref().unwrap_or_default();

                        // A declaration's result is a witness of what the declaration promises about it. What the
                        // body requires of a value that it gets is a witness only where it borrows the value, because
                        // then it speaks of the storage that the body holds.
                        let by_borrow = self.entry.contains(id);
                        let mut subjects = Vec::new();

                        add_subjects(&evidence.condition, by_borrow, &mut subjects);

                        // Without carriers, the evidence speaks of the values that its predicates take.
                        let is_copied = if names.is_empty() {
                            subjects.iter().any(|subject| part_within(value, subject).is_some())
                        } else {
                            (!by_borrow || !subjects.is_empty())
                                && names.iter().any(|name| part_within(value, name).is_some())
                        };

                        if !is_witness || !is_copied {
                            return None;
                        }

                        // Evidence that holds on this path whatever its trusted parts say carries nothing here.
                        let mut facts = self.premises.at(&self.known, location);

                        let is_vacuous = [false, true].into_iter().all(|value| {
                            self.premises.decide(&mut facts, &with_trusted(&evidence.condition, value)) == Some(true)
                        });

                        (!is_vacuous).then(|| evidence.condition.clone())
                    })
                });

                if let Some(guarantee) = guarantee {
                    copied.push(CopiedWitness { source: source(unit, location), guarantee });
                }
            });
        }

        copied
    }

    /// Returns the element that an operation repeats into an array of at least one element, which copies it.
    fn repeated_element(&self, id: MirOperationId) -> Option<&MirOperand> {
        let operation = self.premises.operation(id);

        let MirOperationKind::Aggregate(aggregate) = operation.kind() else {
            return None;
        };

        if aggregate.kind() != MirAggregateKind::RepeatedArray {
            return None;
        }

        let result = operation.result().expect("an array construction has a result");
        let ty = self.premises.unit.value(result).expect("a result is a value of its body").ty();
        let constants = self.premises.constants;

        let TypeData::Array { length, .. } = constants.type_data(ty) else {
            panic!("a repeated array has an array type");
        };

        (!constants.constant_term_integer(*length).is_some_and(|length| length.is_zero()))
            .then(|| &aggregate.operands()[0])
    }
}

/// Adds the values that the trusted predicates of a condition take, or only those that they borrow, by the names that
/// the values have.
fn add_subjects(condition: &ExecutionCondition, by_borrow: bool, into: &mut Vec<ExecutionCondition>) {
    match condition.kind() {
        ExecutionConditionKind::Trusted(claimed) => {
            if let ExecutionConditionKind::Predicate(_, _, arguments) = claimed.kind() {
                into.extend(
                    arguments
                        .iter()
                        .filter(|argument| !by_borrow || is_borrowed(argument))
                        .map(as_value),
                );
            }
        }
        _ => condition.children().for_each(|part| add_subjects(part, by_borrow, into)),
    }
}

/// Whether a predicate argument reaches a value through a borrow, instead of being the value itself.
fn is_borrowed(term: &ExecutionCondition) -> bool {
    match term.kind() {
        ExecutionConditionKind::Borrowed(_) | ExecutionConditionKind::BodyOwner(..) => true,
        ExecutionConditionKind::Projection(_, whole) => is_borrowed(whole),
        _ => false,
    }
}

/// Returns a value by its name instead of by its owner, without the borrow that leads to it.
fn as_value(term: &ExecutionCondition) -> ExecutionCondition {
    match term.kind() {
        ExecutionConditionKind::Borrowed(value) => as_value(value),
        ExecutionConditionKind::BodyOwner(name, ty) => {
            ExecutionCondition::new(ExecutionConditionKind::BodyValue(*name, *ty))
        }
        ExecutionConditionKind::Projection(part, whole) => {
            ExecutionCondition::new(ExecutionConditionKind::Projection(*part, Arc::new(as_value(whole))))
        }
        _ => term.clone(),
    }
}
