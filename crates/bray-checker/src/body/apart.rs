use std::convert::Infallible;

use bray_bound_tree::BoundOperator;
use bray_ir::{
    MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind,
    MirStorageId, MirStorageKind, MirUnit,
};
use bray_symbols::{BorrowKind, SemanticValueStoreError};
use num_bigint::BigInt;

use super::accesses::BodyOwnership;
use super::conflicts::LoanConflict;
use super::dataflow::BodyLocation;
use super::facts::BodyFacts;
use super::known::{compare, integer};
use super::loans::{LoanId, LoanOrigin, Loans, before_reference, is_behind_reference};
use super::obligations::Obligations;
use super::terms::BodyValueName;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Whether two places of the same storage may reach the same memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Overlap {
    /// The places never overlap.
    Apart,
    /// The places select elements of one sequence, and nothing says whether they are the same ones.
    UnknownElements,
    /// The places overlap, or nothing about their elements could show that they don't.
    Meeting,
}

/// How the elements relate that two places select from the same sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Elements {
    /// No element is in both.
    Apart,
    /// Both are the same elements, so the rest of the places decides. For two single elements, it is enough that a
    /// difference in the rest keeps the places apart.
    Same,
    /// Nothing says how they relate.
    Unknown,
    /// Some element is in both.
    Meeting,
}

/// Returns whether two places of the same storage may overlap. `relate` compares what they select from a sequence.
fn overlap<E>(
    first: &[MirProjection],
    second: &[MirProjection],
    mut relate: impl FnMut(&MirProjectionKind, &MirProjectionKind) -> Result<Elements, E>,
) -> Result<Overlap, E> {
    let mut meeting = Overlap::Meeting;

    for (first, second) in first.iter().zip(second) {
        let (first, second) = (first.kind(), second.kind());

        if selects_elements(first) && selects_elements(second) {
            match relate(first, second)? {
                Elements::Apart => return Ok(Overlap::Apart),
                Elements::Same => continue,
                // Different parts of two elements are apart, whether the elements are the same or not.
                Elements::Unknown if !is_range(first) && !is_range(second) => {
                    meeting = Overlap::UnknownElements;

                    continue;
                }
                Elements::Unknown => return Ok(Overlap::UnknownElements),
                Elements::Meeting => return Ok(meeting),
            }
        }

        match (first, second) {
            (first, second) if first == second => {}
            (MirProjectionKind::Field(_), MirProjectionKind::Field(_))
            | (MirProjectionKind::TupleField(_), MirProjectionKind::TupleField(_)) => return Ok(Overlap::Apart),
            (
                MirProjectionKind::ActiveUnionPayloadField { variant: first, .. },
                MirProjectionKind::ActiveUnionPayloadField { variant: second, .. },
            ) if first == second => return Ok(Overlap::Apart),
            _ => return Ok(meeting),
        }
    }

    Ok(meeting)
}

const fn is_range(projection: &MirProjectionKind) -> bool {
    matches!(projection, MirProjectionKind::Slice { .. })
}

/// Compares what two places select from a sequence without looking at any value.
///
/// An index that both places name may have changed between them. That doesn't matter for a single element, because two
/// different elements are apart as well. The elements of two ranges only compare when the ranges start at the same one.
fn relate_by_shape(first: &MirProjectionKind, second: &MirProjectionKind) -> Elements {
    match (first, second) {
        (MirProjectionKind::Slice { .. }, _) | (_, MirProjectionKind::Slice { .. }) => Elements::Unknown,
        (first, second) if first == second => Elements::Same,
        (MirProjectionKind::ElementFromStart(_), MirProjectionKind::ElementFromStart(_))
        | (MirProjectionKind::ElementFromEnd(_), MirProjectionKind::ElementFromEnd(_)) => Elements::Apart,
        _ => Elements::Unknown,
    }
}

/// Returns whether two places of the same storage may overlap, without looking at any value.
pub(super) fn overlap_by_shape(first: &[MirProjection], second: &[MirProjection]) -> Overlap {
    let Ok::<_, Infallible>(overlap) = overlap(first, second, |first, second| Ok(relate_by_shape(first, second)));

    overlap
}

/// Returns whether the place of an access that conflicts with a loan may overlap what the loan borrows, given what is
/// known where the access happens.
pub(super) fn conflict_overlap(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
    borrow: MirOperationId,
    conflict: &LoanConflict,
) -> Result<Overlap, SemanticValueStoreError> {
    let paths = ownership.facts.move_paths();

    let (_, accessed) = paths.named(conflict.storage, &conflict.projections);

    let borrowed = ownership.loans.loans.loan(conflict.loan).place().projections();

    let proof = ElementProof {
        obligations,
        is_in_use: &|block| ownership.is_in_use_at_start(conflict.loan, block),
        borrow: BodyLocation::Operation(borrow),
        access: conflict.location,
    };

    proof.overlap(borrowed, &accessed)
}

/// Returns whether a store puts a borrow of the body behind another reference of an input than the one that the borrow
/// goes through, given what is known where the store happens.
///
/// The two are mutable references in one owned input, and they are different elements of a sequence there. Nothing that
/// the caller lends through two mutable references overlaps, as long as the body leaves them as they came in.
pub(super) fn stored_behind_other_element(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
    loan: LoanId,
    store: MirOperationId,
) -> Result<bool, SemanticValueStoreError> {
    let BodyOwnership { unit, facts, loans, .. } = ownership;

    let operation = unit.operation(store).expect("a store belongs to its body").kind();
    let borrowed = loans.loans.loan(loan);

    let LoanOrigin::Borrow(borrow) = borrowed.origin() else {
        return Ok(false);
    };

    let Some(written) = element_beside(unit, facts, &loans.loans, loan, operation) else {
        return Ok(false);
    };

    let proof = ElementProof {
        obligations,
        is_in_use: &|block| ownership.is_in_use_at_start(loan, block),
        borrow: BodyLocation::Operation(borrow),
        access: BodyLocation::Operation(store),
    };

    let overlap = proof.overlap(before_reference(borrowed.place().projections()), &written)?;

    Ok(overlap == Overlap::Apart && keeps_references(unit, facts, borrowed.place().storage()))
}

/// Returns whether a body stores something behind one element of an owned input while it borrows from what another one
/// leads to, so that only a proof tells whether they are different elements.
pub(super) fn stores_beside_borrowed_element(unit: &MirUnit, facts: &BodyFacts, loans: &Loans<'_>) -> bool {
    loans.ids().any(|loan| {
        unit.operations()
            .iter()
            .any(|operation| element_beside(unit, facts, loans, loan, operation.kind()).is_some())
    })
}

/// Returns the path to the mutable reference in an owned input that a store goes through, when a loan borrows from what
/// a mutable reference in the same input leads to and only their elements can tell the two references apart.
fn element_beside(
    unit: &MirUnit,
    facts: &BodyFacts,
    loans: &Loans<'_>,
    loan: LoanId,
    operation: &MirOperationKind,
) -> Option<Box<[MirProjection]>> {
    let place = loans.loan(loan).place();
    let storage = unit.storage(place.storage()).expect("a borrowed storage belongs to its body");

    if !matches!(storage.kind(), MirStorageKind::Parameter(_)) || !loans.goes_through_mutable(place.projections()) {
        return None;
    }

    let MirOperationKind::Store { destination, .. } = operation else {
        return None;
    };

    let (storage, written) = facts.move_paths().named(destination.storage(), destination.projections());

    if storage != place.storage() || !loans.goes_through_mutable(&written) {
        return None;
    }

    let written = before_reference(&written);

    (overlap_by_shape(before_reference(place.projections()), written) == Overlap::UnknownElements)
        .then(|| written.into())
}

/// Returns whether a body never changes which references a storage holds, except by moving them away.
fn keeps_references(unit: &MirUnit, facts: &BodyFacts, storage: MirStorageId) -> bool {
    let mut keeps = true;

    let mut check = |changed, projections: &[MirProjection], effect| {
        let (changed, projections) = facts.move_paths().named(changed, projections);

        if changed == storage && !is_behind_reference(&projections) {
            keeps &= matches!(
                effect,
                MirPlaceEffect::Read
                    | MirPlaceEffect::Move
                    | MirPlaceEffect::End
                    | MirPlaceEffect::Borrow(BorrowKind::Shared)
            );
        }
    };

    for block in unit.blocks() {
        block.terminator().kind().for_each_place_effect(&mut check);

        block
            .terminator()
            .kind()
            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut check));
    }

    for operation in unit.operations() {
        operation.kind().for_each_place_effect(&mut check);
    }

    keeps
}

pub(super) fn selects_elements(kind: &MirProjectionKind) -> bool {
    matches!(
        kind,
        MirProjectionKind::Index(_)
            | MirProjectionKind::ElementFromStart(_)
            | MirProjectionKind::ElementFromEnd(_)
            | MirProjectionKind::Slice { .. }
    )
}

/// What a place selects from a sequence. A range without a start or an end reaches to that side of the sequence.
enum Selected {
    One(ExecutionCondition),
    Range {
        start: Option<ExecutionCondition>,
        end: Option<ExecutionCondition>,
    },
}

/// Proves how the elements of a loan relate to those of an access.
pub(super) struct ElementProof<'proof> {
    pub(super) obligations: &'proof Obligations<'proof>,
    /// Whether the loan can still matter after a block starts.
    pub(super) is_in_use: &'proof dyn Fn(MirBlockId) -> bool,
    pub(super) borrow: BodyLocation,
    pub(super) access: BodyLocation,
}

impl ElementProof<'_> {
    /// Returns whether the borrowed place and the accessed place of the same storage may overlap.
    pub(super) fn overlap(
        &self,
        borrowed: &[MirProjection],
        accessed: &[MirProjection],
    ) -> Result<Overlap, SemanticValueStoreError> {
        overlap(borrowed, accessed, |borrowed, accessed| {
            match relate_by_shape(borrowed, accessed) {
                Elements::Unknown => self.relate(borrowed, accessed),
                known => Ok(known),
            }
        })
    }

    fn relate(
        &self,
        borrowed: &MirProjectionKind,
        accessed: &MirProjectionKind,
    ) -> Result<Elements, SemanticValueStoreError> {
        let borrowed = self.selected(borrowed, self.borrow);
        let accessed = self.selected(accessed, self.access);

        let (Some(borrowed), Some(accessed)) = (borrowed, accessed) else {
            return Ok(Elements::Unknown);
        };

        // A name in the loan's terms may stand for another value by now.
        if !borrowed.terms().all(|term| self.still_stands(term)) {
            return Ok(Elements::Unknown);
        }

        let apart = match (&borrowed, &accessed) {
            (Selected::One(first), Selected::One(second)) => {
                vec![compare(
                    BoundOperator::NotEqual,
                    first.clone(),
                    second.clone(),
                )]
            }
            (Selected::One(one), Selected::Range { start, end })
            | (Selected::Range { start, end }, Selected::One(one)) => [
                start
                    .as_ref()
                    .map(|start| compare(BoundOperator::Less, one.clone(), start.clone())),
                end.as_ref()
                    .map(|end| compare(BoundOperator::LessEqual, end.clone(), one.clone())),
            ]
            .into_iter()
            .flatten()
            .collect(),
            (
                Selected::Range { start: first_start, end: first_end },
                Selected::Range { start: second_start, end: second_end },
            ) => [(first_end, second_start), (second_end, first_start)]
                .into_iter()
                .filter_map(|(end, start)| Some(compare(BoundOperator::LessEqual, end.clone()?, start.clone()?)))
                .collect::<Vec<_>>(),
        };

        for goal in &apart {
            if self.holds(goal)? {
                return Ok(Elements::Apart);
            }
        }

        if self.are_same(&borrowed, &accessed)? {
            return Ok(Elements::Same);
        }

        let is_certain = apart
            .iter()
            .all(|goal| matches!(goal.kind(), ExecutionConditionKind::Boolean(false)));

        Ok(if is_certain {
            Elements::Meeting
        } else {
            Elements::Unknown
        })
    }

    fn are_same(&self, first: &Selected, second: &Selected) -> Result<bool, SemanticValueStoreError> {
        let equal = |first: &Option<ExecutionCondition>, second: &Option<ExecutionCondition>| match (first, second) {
            (None, None) => Ok(true),
            (Some(first), Some(second)) => self.holds(&compare(BoundOperator::Equal, first.clone(), second.clone())),
            _ => Ok(false),
        };

        match (first, second) {
            (Selected::One(first), Selected::One(second)) => {
                self.holds(&compare(BoundOperator::Equal, first.clone(), second.clone()))
            }
            (
                Selected::Range { start: first_start, end: first_end },
                Selected::Range { start: second_start, end: second_end },
            ) => Ok(equal(first_start, second_start)? && equal(first_end, second_end)?),
            _ => Ok(false),
        }
    }

    fn holds(&self, goal: &ExecutionCondition) -> Result<bool, SemanticValueStoreError> {
        Ok(!goal.contains_unknown() && self.obligations.holds(self.access, goal)?)
    }

    /// Returns what a step selects, with the values that its positions have at a location.
    fn selected(&self, kind: &MirProjectionKind, location: BodyLocation) -> Option<Selected> {
        let premises = &self.obligations.premises;
        let term = |operand: &MirOperand| premises.terms.operand_at(location, operand);

        match kind {
            MirProjectionKind::Index(index) => Some(Selected::One(term(index))),
            MirProjectionKind::ElementFromStart(index) => {
                let (_, length) = premises.length?;

                Some(Selected::One(integer(length.ty, BigInt::from(*index))))
            }
            MirProjectionKind::Slice { start, end } => Some(Selected::Range {
                start: start.as_ref().map(term),
                end: end.as_ref().map(term),
            }),
            _ => None,
        }
    }

    /// Returns whether a term still says what it said when the loan was made.
    ///
    /// A name gets a new value when the block that defines it runs again. The term is still right when the loan can't
    /// be in use there.
    fn still_stands(&self, term: &ExecutionCondition) -> bool {
        match term.kind() {
            ExecutionConditionKind::BodyValue(BodyValueName::Inside { .. }, _)
            | ExecutionConditionKind::JoinPath(_)
            | ExecutionConditionKind::Unknown => false,
            ExecutionConditionKind::BodyValue(name, _) => self
                .obligations
                .premises
                .terms
                .definition(*name)
                .is_none_or(|block| !(self.is_in_use)(block)),
            _ => term.children().all(|child| self.still_stands(child)),
        }
    }
}

impl Selected {
    fn terms(&self) -> impl Iterator<Item = &ExecutionCondition> {
        let (first, second) = match self {
            Self::One(one) => (Some(one), None),
            Self::Range { start, end } => (start.as_ref(), end.as_ref()),
        };

        first.into_iter().chain(second)
    }
}
