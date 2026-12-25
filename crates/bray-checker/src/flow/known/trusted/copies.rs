//! Copies of values that carry trusted guarantees, and moves of parts out of them.

use std::sync::Arc;

use bray_bound_tree::{CheckedMemoryOperationKind, PatternOperation, StorageProjection};
use bray_diagnostics::DiagnosticWitnessTransferKind as Transfer;
use bray_ir::{
    MirAggregateKind, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirProjectionKind, MirStorageKind,
};
use bray_symbols::{TypeData, TypeId};

use super::collect::with_trusted;
use super::flow::EvidenceFlow;
use super::model::{Evidence, FoundEvidence, Standing, TrustedConditions};
use crate::execution_guarantees::parts::{part_of, part_within};
use crate::flow::accesses::source;
use crate::flow::dataflow::BodyLocation;
use crate::flow::dense::DenseIndex;
use crate::flow::needs::{handed_on, moved_part, moves_a_part};
use crate::flow::parts::pattern_component;
use crate::flow::terms::{BodyTerms, BodyValueName};
use crate::flow::unproven::TransferredWitness;
use crate::{ExecutionCondition, ExecutionConditionKind};

impl TrustedConditions<'_, '_> {
    /// Whether some evidence is a guarantee that a copy of a value could share, or that a move could take apart.
    pub(super) fn have_witnesses(&self) -> bool {
        self.evidence.iter().any(|evidence| self.is_witness(evidence))
    }

    /// Whether evidence belongs to the value that carries it. The language's own predicates speak of the storage that
    /// they name instead, and what a type requires holds for every value of it.
    fn is_witness(&self, evidence: &Evidence) -> bool {
        evidence.by_type.is_none() && !self.speaks_only_of_built_ins(&evidence.condition)
    }

    /// Finds the copies of values that carry trusted guarantees, and the moves of parts out of them, while the guarantees
    /// stand. No copy contract says how a copy would share them, so the copy is rejected. A guarantee belongs to its
    /// complete carrier, so moving a part that it speaks of out of the carrier is rejected too.
    pub(super) fn transferred_witnesses(
        &self,
        found: &FoundEvidence,
        flow: &EvidenceFlow<'_, '_>,
        owners: &BodyTerms<'_>,
    ) -> Vec<TransferredWitness> {
        let unit = self.premises.unit;
        let mut transferred = Vec::new();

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

            let hands_on = handed_on(self.premises.block(*block).terminator().kind())
                .any(|operand| copies_value(operand) || moved_part(operand).is_some());

            let transfers = hands_on
                || self.premises.block(*block).operations().iter().any(|id| {
                    let kind = self.premises.operation(*id).kind();
                    let mut transfers = self.repeated_element(*id).is_some() || moves_a_part(kind);

                    kind.for_each_operand(|operand| transfers |= copies_value(operand));

                    transfers
                });

            if !transfers {
                continue;
            }

            let mut standing = Vec::new();

            found
                .standing
                .replay(flow, unit, *block, |_, state| standing.push(state.clone()));

            let mut standing = standing.into_iter();

            owners.visit_block(*block, |location, terms| {
                let standing = standing.next().expect("both visits go through the same locations");

                let Some(standing) = standing else {
                    return;
                };

                let id = match location {
                    BodyLocation::Operation(id) => id,
                    // The result of the body or of an inner block leaves the value that it was a part of too.
                    BodyLocation::Terminator(block) => {
                        let found = handed_on(self.premises.block(block).terminator().kind()).find_map(|operand| {
                            let (place, copied) = match operand {
                                MirOperand::Copy(place) if copies_value(operand) => (place, Some(place.ty())),
                                _ => (moved_part(operand)?, None),
                            };

                            self.transferred_guarantee(location, &standing, &terms.place(place), copied)
                        });

                        if let Some((kind, guarantee)) = found {
                            transferred.push(TransferredWitness { kind, source: source(unit, location), guarantee });
                        }

                        return;
                    }
                };

                let kind = self.premises.operation(id).kind();

                // A call gets its arguments for its own run, and its declaration says what it keeps of them. So does a
                // temporary that only hands a value on, and a borrow of a raw place, which keeps nothing of the pointer
                // that it borrows through. None of them copies a value.
                let is_handed_on = match kind {
                    MirOperationKind::Cleanup { .. } | MirOperationKind::Call(_) => true,
                    MirOperationKind::Memory(memory) => matches!(
                        memory.kind(),
                        CheckedMemoryOperationKind::BorrowFrom { .. }
                            | CheckedMemoryOperationKind::BorrowRangeFrom { .. }
                    ),
                    MirOperationKind::Store { destination, .. } => matches!(
                        unit.storage(destination.storage()).map(|storage| storage.kind()),
                        Some(MirStorageKind::Temporary)
                    ),
                    _ => false,
                };

                // Each value with its type when it is copied.
                let mut values = Vec::new();

                kind.for_each_operand(|operand| match operand {
                    MirOperand::Copy(place) if !is_handed_on && copies_value(operand) => {
                        values.push((terms.place(place), Some(place.ty())));
                    }
                    _ => values.extend(moved_part(operand).map(|place| (terms.place(place), None))),
                });

                // A raw read moves the value out of the place that the pointer addresses.
                if let MirOperationKind::Memory(memory) = kind
                    && memory.kind().moving_read_type().is_some()
                    && let Some(place) = terms.addressed(&memory.operands()[0])
                {
                    values.push((terms.place(&place), None));
                }

                if let MirOperationKind::PatternProjection {
                    subject,
                    projection,
                    operation: PatternOperation::Consume,
                } = kind
                    && let Some(part) = pattern_component(
                        *projection,
                        unit.operand_type(subject).expect("a pattern subject belongs to its body"),
                        self.premises.constants,
                    )
                {
                    values.push((part_of(&terms.operand(subject), part), None));
                }

                if !is_handed_on && let Some(element) = self.repeated_element(id) {
                    values.push((terms.operand(element), unit.operand_type(element)));
                }

                let mut found = values
                    .iter()
                    .find_map(|(value, copied)| self.transferred_guarantee(location, &standing, value, *copied));

                // A copy through a reference that the terms can't follow may copy any value of its type in the places
                // that the reference reaches.
                kind.for_each_operand(|operand| {
                    if found.is_none()
                        && !is_handed_on
                        && copies_value(operand)
                        && let MirOperand::Copy(place) = operand
                        && let Some(reference) = reference_to(place)
                        && is_opaque(&terms.place(place))
                    {
                        let reached = owners
                            .reached_at(location, &MirOperand::Copy(reference))
                            .iter()
                            .map(|reached| terms.place(reached))
                            .collect::<Vec<_>>();

                        found = self
                            .copied_through(location, &standing, &reached, place.ty())
                            .map(|guarantee| (Transfer::Copy, guarantee));
                    }
                });

                if let Some((kind, guarantee)) = found {
                    transferred.push(TransferredWitness { kind, source: source(unit, location), guarantee });
                }
            });
        }

        transferred
    }

    /// Returns a guarantee that stands at a location and that a copy of a value, or a move of it out of the value that it
    /// is a part of, would transfer. A copied value comes with its type.
    fn transferred_guarantee(
        &self,
        location: BodyLocation,
        standing: &Standing,
        value: &ExecutionCondition,
        copied: Option<TypeId>,
    ) -> Option<(Transfer, ExecutionCondition)> {
        let transfer = if copied.is_some() {
            Transfer::Copy
        } else {
            Transfer::Separation
        };

        standing.evidence.iter().find_map(|(id, names)| {
            let evidence = &self.evidence[id.index()];

            if !self.is_witness(evidence) {
                return None;
            }

            let names = names.as_deref().unwrap_or_default();

            // A declaration's result is a witness of what the declaration promises about it. What the body requires of a
            // value that it gets is a witness only where it borrows the value, because then it speaks of the storage
            // that the body holds.
            let by_borrow = self.entry.contains(id);
            let mut subjects = Vec::new();

            add_subjects(&evidence.condition, by_borrow, &mut subjects);

            let is_transferred = match copied {
                // Without carriers, the evidence speaks of the values that its predicates take.
                Some(ty) if names.is_empty() => subjects.iter().any(|subject| self.copies(value, ty, subject)),
                Some(ty) => {
                    (!by_borrow || !subjects.is_empty()) && names.iter().any(|name| self.copies(value, ty, name))
                }
                // Without carriers, the evidence belongs to the complete values around those values.
                None if names.is_empty() => subjects.iter().any(|subject| {
                    let (complete, path) = complete_value(subject);

                    separates(&complete, value, &[path])
                }),
                None => {
                    (!by_borrow || !subjects.is_empty())
                        && evidence
                            .carriers
                            .iter()
                            .zip(names)
                            .any(|(carrier, name)| separates(name, value, &carrier.parts))
                }
            };

            if !is_transferred {
                return None;
            }

            // Evidence that holds on this path whatever its trusted parts say carries nothing here.
            let mut facts = self.premises.at(&self.known, location);

            let is_vacuous = [false, true]
                .into_iter()
                .all(|value| self.premises.decide(&mut facts, &with_trusted(&evidence.condition, value)) == Some(true));

            (!is_vacuous).then(|| (transfer, evidence.condition.clone()))
        })
    }

    /// Whether a copy of a value of a type may copy a part of it too. What the value reaches through a borrow keeps its
    /// one owner.
    fn copies(&self, value: &ExecutionCondition, ty: TypeId, part: &ExecutionCondition) -> bool {
        part_within(value, part).is_some_and(|path| self.owns_part(ty, &path) != Some(false))
    }

    /// Returns a guarantee that stands at a location and speaks of a value that a copy of a value of a type, taken in one
    /// of the reached places, may duplicate: the value itself, or a value around it within the reached place.
    fn copied_through(
        &self,
        location: BodyLocation,
        standing: &Standing,
        reached: &[ExecutionCondition],
        ty: TypeId,
    ) -> Option<ExecutionCondition> {
        let types = self.premises.groups.types();

        let may_copy = |subject: &ExecutionCondition| {
            reached.iter().any(|place| {
                part_within(place, subject).is_some_and(|path| {
                    (0..=path.len()).any(|depth| {
                        let part = path[..depth].iter().fold(place.clone(), |whole, part| part_of(&whole, *part));

                        types.type_of(&part) == Some(ty)
                    })
                })
            })
        };

        standing.evidence.keys().find_map(|id| {
            let evidence = &self.evidence[id.index()];

            if !self.is_witness(evidence) {
                return None;
            }

            let mut subjects = Vec::new();

            add_subjects(&evidence.condition, self.entry.contains(id), &mut subjects);

            if !subjects.iter().any(may_copy) {
                return None;
            }

            let mut facts = self.premises.at(&self.known, location);

            let is_vacuous = [false, true]
                .into_iter()
                .all(|value| self.premises.decide(&mut facts, &with_trusted(&evidence.condition, value)) == Some(true));

            (!is_vacuous).then(|| evidence.condition.clone())
        })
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

/// Returns the reference that a place reaches its value through first, when it reaches it through one.
fn reference_to(place: &MirPlace) -> Option<MirPlace> {
    let depth = place
        .projections()
        .iter()
        .position(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))?;

    let ty = place.projections()[depth].source_type();

    Some(MirPlace::new(place.storage(), place.projections()[..depth].iter().cloned(), ty))
}

/// Whether a value is one that the terms can't follow to a place, such as what a reference that a call returns reaches.
fn is_opaque(value: &ExecutionCondition) -> bool {
    match value.kind() {
        ExecutionConditionKind::Projection(_, whole) => is_opaque(whole),
        ExecutionConditionKind::BodyValue(name, _) | ExecutionConditionKind::BodyOwner(name, _) => {
            matches!(name, BodyValueName::Value(_))
        }
        _ => value.contains_unknown(),
    }
}

/// Returns the complete value that a guarantee about a value belongs to, with the path to the value in it: the struct or
/// union that holds the value as a field, or else the value itself.
fn complete_value(value: &ExecutionCondition) -> (ExecutionCondition, Vec<StorageProjection>) {
    match value.kind() {
        ExecutionConditionKind::Projection(part, whole) if is_field(part) => (whole.as_ref().clone(), vec![*part]),
        _ => (value.clone(), Vec::new()),
    }
}

/// Whether a value is a field of a carrier, or lies within one, under the name that the carrier has, and holds a part
/// that a guarantee speaks of or lies within one. The value inside a nullable, and an element, is a value of its own.
fn separates(carrier: &ExecutionCondition, value: &ExecutionCondition, parts: &[Vec<StorageProjection>]) -> bool {
    part_within(carrier, value).is_some_and(|path| {
        path.first().is_some_and(is_field) && parts.iter().any(|part| part.starts_with(&path) || path.starts_with(part))
    })
}

pub(super) const fn is_field(part: &StorageProjection) -> bool {
    matches!(
        part,
        StorageProjection::ProductField(_) | StorageProjection::ActiveUnionPayloadField { .. }
    )
}

/// Adds the values that the trusted predicates of a condition take, or only those that they borrow, by the names that
/// the values have.
fn add_subjects(condition: &ExecutionCondition, by_borrow: bool, into: &mut Vec<ExecutionCondition>) {
    match condition.kind() {
        ExecutionConditionKind::Trusted(claimed) => {
            if let ExecutionConditionKind::Predicate(_, arguments) = claimed.kind() {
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
pub(super) fn is_borrowed(term: &ExecutionCondition) -> bool {
    match term.kind() {
        ExecutionConditionKind::Borrowed(_) | ExecutionConditionKind::BodyOwner(..) => true,
        ExecutionConditionKind::Projection(_, whole) => is_borrowed(whole),
        _ => false,
    }
}

/// Returns a value by its name instead of by its owner, without the borrow that leads to it.
pub(super) fn as_value(term: &ExecutionCondition) -> ExecutionCondition {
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
