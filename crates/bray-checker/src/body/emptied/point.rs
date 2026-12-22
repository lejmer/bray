use bray_ir::{MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId, MirTerminatorKind};
use bray_symbols::{SemanticValueStoreError, TypeId};

use super::search::{OwedId, Search};
use crate::body::accesses::BodyOwnership;
use crate::body::apart::{ElementProof, Overlap, overlap_by_shape};
use crate::body::dataflow::{BodyLocation, ForwardResults, body_block, body_operation};
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::initialization::{InitializationState, InitializationStatus};
use crate::body::loans::{Loan, LoanOrigin, is_behind_reference};

/// One point of a body where it owes values.
pub(super) struct Point<'point, 'body> {
    pub(super) search: &'point Search<'body>,
    pub(super) owed: &'point ForwardResults<DenseSet<OwedId>>,
    pub(super) location: BodyLocation,
    pub(super) initialized: &'point InitializationState,
    pub(super) needs_cleanup: &'point dyn Fn(TypeId) -> bool,
}

impl Point<'_, '_> {
    /// Returns the owed values that the body needs at this point.
    pub(super) fn violations(&self, state: &DenseSet<OwedId>) -> Result<Vec<OwedId>, SemanticValueStoreError> {
        let BodyOwnership { unit, facts, loans, .. } = self.search.ownership;
        let mut accesses = Vec::new();
        let mut found = Vec::new();

        let mut access = |storage, projections: &[MirProjection], effect| {
            accesses.push((storage, Box::<[MirProjection]>::from(projections), effect));
        };

        match self.location {
            BodyLocation::Operation(id) => {
                let operation = body_operation(unit, id);

                // A pointer that lowering makes to reach a place is no access, and an address needs no value.
                let is_address = matches!(operation.kind(), MirOperationKind::Borrow { .. })
                    && (self.search.written.contains(&id)
                        || operation.result().is_none_or(|result| loans.loans.created_by(result).is_none()));

                if !is_address {
                    operation.kind().for_each_place_effect(&mut access);
                }
            }
            BodyLocation::Terminator(block) => {
                let terminator = body_block(unit, block).terminator().kind();

                terminator.for_each_place_effect(&mut access);
                terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut access));

                let mut leads_on = matches!(terminator, MirTerminatorKind::Unreachable);
                let mut repeats = Vec::new();

                terminator.for_each_successor_edge(|successor| {
                    leads_on = true;

                    if facts.dominates(successor.target(), block) {
                        repeats.push(successor.target());
                    }
                });

                // Storage that the block leaves behind is new when a loop comes around again.
                let mut remaining = state.clone();

                self.search.forget_ended(&mut remaining, self.location);

                found.extend(state.iter().filter(|owed| {
                    let (moved, loan) = self.search.owed[owed.index()];

                    let operation = self.search.moves[moved].operation;
                    let start = facts.block(BodyLocation::Operation(operation));

                    // Whoever gets the control back expects a value in what it lent. A loop that comes around again
                    // moves another value, and the pointer stands for another place by then.
                    !leads_on && loans.loans.is_outside(loan)
                        || remaining.contains(*owed) && repeats.iter().any(|header| facts.dominates(*header, start))
                }));
            }
        }

        for (storage, projections, effect) in accesses {
            let (storage, projections) = facts.move_paths().named(storage, &projections);

            for owed in state.iter() {
                if self.search.loan(owed).place().storage() == storage
                    && !self.search.is_named_more_exactly(owed)
                    && self.needs_value(owed, storage, &projections, effect)?
                {
                    found.push(owed);
                }
            }
        }

        Ok(found)
    }

    /// Whether an effect on a place in the storage of an owed value needs the value.
    fn needs_value(
        &self,
        owed: OwedId,
        storage: MirStorageId,
        projections: &[MirProjection],
        effect: MirPlaceEffect,
    ) -> Result<bool, SemanticValueStoreError> {
        let ownership = self.search.ownership;
        let loan = self.search.loan(owed);
        let borrowed = loan.place().projections();

        let ends = effect == MirPlaceEffect::End
            || matches!(self.location, BodyLocation::Operation(id)
                if matches!(body_operation(ownership.unit, id).kind(), MirOperationKind::Cleanup { .. }));

        if ends {
            let ended = projections.last().map_or_else(
                || {
                    ownership
                        .unit
                        .storage(storage)
                        .expect("an ended storage belongs to its body")
                        .ty()
                },
                MirProjection::result_type,
            );

            let is_there = ownership.facts.move_paths().holding(storage, projections).is_none_or(|path| {
                self.initialized.status(ownership.facts.move_paths(), path) != InitializationStatus::Uninitialized
            });

            return Ok(is_there
                && (self.needs_cleanup)(ended)
                && overlap_by_shape(borrowed, projections) != Overlap::Apart
                && !is_behind_reference(&borrowed[projections.len().min(borrowed.len())..]));
        }

        // A slice has its length without any of its elements.
        if effect == MirPlaceEffect::Measure
            || effect == MirPlaceEffect::Initialize && lies_in(loan, projections)
        {
            return Ok(false);
        }

        match overlap_by_shape(borrowed, projections) {
            Overlap::Apart => Ok(false),
            Overlap::Meeting => Ok(true),
            Overlap::UnknownElements => {
                let LoanOrigin::Borrow(borrow) = loan.origin() else {
                    return Ok(true);
                };

                let id = self.search.owed[owed.index()].1;

                // The positions in the borrow keep their meaning as long as nothing that still holds it comes around.
                let is_in_use = |block| {
                    let held = self.search.ownership.loans.held.entry(block);

                    !held.holders(&ownership.loans.loans, id).is_empty()
                        || self.owed.entry(block).iter().any(|owed| self.search.owed[owed.index()].1 == id)
                };

                let proof = ElementProof {
                    obligations: self.search.obligations,
                    is_in_use: &is_in_use,
                    borrow: BodyLocation::Operation(borrow),
                    access: self.location,
                };

                Ok(proof.overlap(borrowed, projections)? != Overlap::Apart)
            }
        }
    }
}

/// Whether the borrowed place of a loan lies in a place of the same storage, and not only behind a reference in it.
pub(super) fn lies_in(loan: &Loan, projections: &[MirProjection]) -> bool {
    let borrowed = loan.place().projections();

    borrowed.starts_with(projections) && !is_behind_reference(&borrowed[projections.len()..])
}
