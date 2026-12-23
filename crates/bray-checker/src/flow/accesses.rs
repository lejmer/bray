use std::collections::BTreeMap;
use std::iter::successors;

use bray_bound_tree::StorageAccessId;
use bray_declarations::SyntaxAnchor;
use bray_ir::{
    MirBlockId, MirOperand, MirOperationKind, MirPatternPredicate, MirPlace, MirPlaceEffect, MirProjection,
    MirSourceAnchor, MirStorageId, MirUnit,
};
use bray_symbols::SemanticValueStoreError;

use super::apart::{Overlap, conflict_overlap, overlap_by_shape, stores_beside_borrowed_element};
use super::conflicts::{LoanConflicts, loan_conflicts};
use super::dataflow::BodyLocation;
use super::facts::BodyFacts;
use super::loans::{BodyLoans, LoanId, LoanOrigin};
use super::moves::{Move, missing_values};
use super::obligations::Obligations;
use super::paths::MovePaths;
use super::reached::replaced_owners;

/// Which parts of a body's storage hold a value and who holds each borrow, at every point of the body, and where the
/// body uses a place against a borrow of it.
pub struct BodyOwnership<'body> {
    pub(super) unit: &'body MirUnit,
    pub(super) facts: &'body BodyFacts,
    pub(super) loans: &'body BodyLoans<'body>,
    pub(super) conflicts: LoanConflicts,
}

impl<'body> BodyOwnership<'body> {
    /// Solves the ownership of one body, given its loans.
    pub fn new(unit: &'body MirUnit, facts: &'body BodyFacts, loans: &'body BodyLoans<'body>) -> Self {
        Self {
            unit,
            facts,
            loans,
            // A cleanup of what its owner holds may read every borrow in it.
            conflicts: loan_conflicts(unit, facts, &loans.loans, &loans.held, &|_| true),
        }
    }

    /// Whether an access is only valid with a proof: one into the payload of a union or the value of a nullable, one
    /// that conflicts with a borrow unless they reach different elements, or one that stores a borrow of what one
    /// element leads to behind another.
    pub fn needs_proofs(&self) -> bool {
        let reaches_borrowed_elements = self.conflicts.accesses.iter().any(|conflict| {
            let (_, accessed) = self.facts.move_paths().named(conflict.storage, &conflict.projections);

            let borrowed = self.loans.loans.loan(conflict.loan).place().projections();

            overlap_by_shape(borrowed, &accessed) == Overlap::UnknownElements
        });

        reaches_borrowed_elements
            || accesses_conditional_part(self.unit, self.facts.move_paths())
            || stores_beside_borrowed_element(self.unit, self.facts, &self.loans.loans)
    }

    /// Returns whether something that may hold a loan can still be used after a block starts.
    pub(super) fn is_in_use_at_start(&self, loan: LoanId, block: MirBlockId) -> bool {
        self.conflicts
            .is_in_use_at_start(&self.loans.loans, &self.loans.held, loan, block)
    }
}

/// An access of the program that its body doesn't allow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RejectedAccess {
    /// The planned access.
    pub access: StorageAccessId,
    /// What the access does to its place.
    pub effect: MirPlaceEffect,
    /// Why the body doesn't allow it.
    pub reason: AccessRejection,
}

/// Why a body doesn't allow an access.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AccessRejection {
    /// The value was moved away by these accesses.
    Moved(Box<[RejectionOrigin]>),
    /// Borrows are still in use.
    Borrowed {
        /// Where the borrows were made.
        origins: Box<[RejectionOrigin]>,
        /// Whether the access is only rejected because nothing shows that it selects other elements than the borrows.
        unknown_elements: bool,
    },
    /// The union may hold another variant than the one that the access reaches into.
    InactivePayload,
    /// The nullable may be `none` where the access reaches into its value.
    AbsentValue,
}

/// The earlier operation that makes a body reject an access.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RejectionOrigin {
    /// A planned access of the body.
    Access(StorageAccessId),
    /// A construct of the body's source.
    Source(SyntaxAnchor),
}

/// Finds the accesses of the program that the body doesn't allow, one reason for each access.
///
/// A place that lowering reaches for itself has no planned access. The access that it serves is checked on its own.
pub fn rejected_accesses(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
) -> Result<Vec<RejectedAccess>, SemanticValueStoreError> {
    let BodyOwnership {
        unit,
        facts,
        loans: BodyLoans { loans, initialized, .. },
        conflicts,
    } = ownership;

    let mut rejected = BTreeMap::new();

    for access in missing_parts(unit, facts, obligations)? {
        rejected.entry(access.access).or_insert(access);
    }

    let planned = |location, storage, projections: &[_]| planned_access(unit, location, storage, projections);

    for missing in missing_values(unit, facts, initialized, &planned) {
        let access = missing.access;

        if missing.moves.is_empty() {
            continue;
        }

        rejected.entry(access).or_insert_with(|| RejectedAccess {
            access,
            effect: missing.effect,
            reason: AccessRejection::Moved(missing.moves.iter().filter_map(|moved| move_origin(unit, moved)).collect()),
        });
    }

    let mut borrowed = BTreeMap::<_, (MirPlaceEffect, Vec<Option<SyntaxAnchor>>, bool)>::new();

    for conflict in &conflicts.accesses {
        let access = planned_access(unit, conflict.location, conflict.storage, &conflict.projections)
            .or_else(|| access_through(unit, conflict.storage).filter(|_| conflict.projections.is_empty()));

        if let Some(access) = access {
            let (borrow, overlap) = match loans.loan(conflict.loan).origin() {
                LoanOrigin::Borrow(borrow) => (
                    source(unit, BodyLocation::Operation(borrow)),
                    conflict_overlap(ownership, obligations, borrow, conflict)?,
                ),
                // The default borrows the whole input.
                LoanOrigin::Default(holder) => {
                    let holder = unit.storage(holder).expect("an input belongs to its body");

                    let source = match holder.source() {
                        MirSourceAnchor::Source(source) => Some(source.source_anchor()),
                        _ => None,
                    };

                    (source, Overlap::Meeting)
                }
                origin => panic!("no access conflicts with a borrow that came in, {origin:?}"),
            };

            if overlap == Overlap::Apart {
                continue;
            }

            let (_, borrows, unknown_elements) =
                borrowed.entry(access).or_insert_with(|| (conflict.effect, Vec::new(), true));

            borrows.push(borrow);
            *unknown_elements &= overlap == Overlap::UnknownElements;
        }
    }

    for replaced in replaced_owners(unit, facts, loans) {
        if let Some(access) = planned_access(unit, replaced.location, replaced.storage, &replaced.projections) {
            let (_, borrows, unknown_elements) =
                borrowed.entry(access).or_insert_with(|| (replaced.effect, Vec::new(), true));

            borrows.push(source(unit, BodyLocation::Operation(replaced.made)));
            *unknown_elements &= replaced.unknown_elements;
        }
    }

    for (access, (effect, borrows, unknown_elements)) in borrowed {
        let mut origins = Vec::with_capacity(borrows.len());

        for borrow in borrows.into_iter().flatten().map(RejectionOrigin::Source) {
            if !origins.contains(&borrow) {
                origins.push(borrow);
            }
        }

        rejected.entry(access).or_insert_with(|| RejectedAccess {
            access,
            effect,
            reason: AccessRejection::Borrowed { origins: origins.into(), unknown_elements },
        });
    }

    Ok(rejected.into_values().collect())
}

/// Returns whether the program reaches a part that its owner holds only in one state, which needs a proof of the state.
fn accesses_conditional_part(unit: &MirUnit, paths: &MovePaths) -> bool {
    unit.blocks_with_ids()
        .flat_map(|(block, _)| locations(unit, block))
        .any(|location| {
            let mut found = false;

            for_each_planned_place(unit, location, |place, _| {
                found |= place.access().is_some() && !required_states(paths, place).is_empty();
            });

            found
        })
}

/// Finds the accesses into a union's payload or a nullable's value where the owner isn't known to hold it.
fn missing_parts(
    unit: &MirUnit,
    facts: &BodyFacts,
    obligations: &Obligations<'_>,
) -> Result<Vec<RejectedAccess>, SemanticValueStoreError> {
    let mut missing = Vec::new();

    for block in facts.order() {
        for location in locations(unit, *block) {
            let mut accesses = Vec::new();

            for_each_planned_place(unit, location, |place, effect| {
                if let Some(access) = place.access() {
                    accesses.push((access, required_states(facts.move_paths(), place), effect));
                }
            });

            for (access, states, effect) in accesses {
                for (owner, state) in states {
                    if !obligations.matches_pattern(location, owner, state)? {
                        let reason = if state == MirPatternPredicate::NullablePresent {
                            AccessRejection::AbsentValue
                        } else {
                            AccessRejection::InactivePayload
                        };

                        missing.push(RejectedAccess { access, effect, reason });

                        break;
                    }
                }
            }
        }
    }

    Ok(missing)
}

/// Returns the owners on the way to a place that hold the next part only in one state, with that state. A place behind
/// a pointer that lowering made has the owners of the place that the pointer addresses.
fn required_states(paths: &MovePaths, place: &MirPlace) -> Vec<(MirPlace, MirPatternPredicate)> {
    let (storage, projections) = paths.named(place.storage(), place.projections());

    projections
        .iter()
        .enumerate()
        .filter_map(|(depth, projection)| {
            let state = projection.kind().required_pattern()?;
            let owner = MirPlace::new(storage, projections[..depth].iter().cloned(), projection.source_type());

            Some((owner, state))
        })
        .collect()
}

/// Returns the operations of a block and its terminator, in execution order.
pub(super) fn locations(unit: &MirUnit, block: MirBlockId) -> impl Iterator<Item = BodyLocation> {
    unit.block(block)
        .expect("a checked block belongs to its body")
        .operations()
        .iter()
        .map(|operation| BodyLocation::Operation(*operation))
        .chain([BodyLocation::Terminator(block)])
}

/// Returns the source construct of a location, in a body that has source.
pub(super) fn source(unit: &MirUnit, location: BodyLocation) -> Option<SyntaxAnchor> {
    let source = match location {
        BodyLocation::Operation(operation) => unit.operation(operation).expect("a location lies in its body").source(),
        BodyLocation::Terminator(block) => {
            unit.block(block).expect("a location lies in its body").terminator().source()
        }
    };

    match source {
        MirSourceAnchor::Source(origin) => Some(origin.source_anchor()),
        _ => None,
    }
}

/// Returns the planned access of a move, or the source of its location when the program planned none.
pub(super) fn move_origin(unit: &MirUnit, moved: &Move) -> Option<RejectionOrigin> {
    planned_access(unit, moved.location, moved.storage, &moved.projections)
        .map(RejectionOrigin::Access)
        .or_else(|| source(unit, moved.location).map(RejectionOrigin::Source))
}

/// Returns the planned access with which a location reaches a place.
pub(super) fn planned_access(
    unit: &MirUnit,
    location: BodyLocation,
    storage: MirStorageId,
    projections: &[MirProjection],
) -> Option<StorageAccessId> {
    let mut planned = None;

    for_each_planned_place(unit, location, |place, _| {
        if place.storage() == storage && place.projections() == projections {
            planned = planned.or(place.access());
        }
    });

    planned
}

/// Returns the planned access of the place that a pointer of lowering leads to.
fn access_through(unit: &MirUnit, pointer: MirStorageId) -> Option<StorageAccessId> {
    let addressed = |storage| unit.storage(storage).expect("a storage belongs to its body").addresses();
    let mut access = None;

    addressed(pointer)?;

    for location in unit.blocks_with_ids().flat_map(|(block, _)| locations(unit, block)) {
        for_each_planned_place(unit, location, |place, _| {
            let mut storages = successors(Some(place.storage()), |storage| Some(addressed(*storage)?.storage()));

            if storages.any(|storage| storage == pointer) {
                access = access.or(place.access());
            }
        });
    }

    access
}

/// Visits the places that the program itself can name at a location: the operands, what an operation borrows and where
/// it stores its result.
pub(super) fn for_each_planned_place(
    unit: &MirUnit,
    location: BodyLocation,
    mut visit: impl FnMut(&MirPlace, MirPlaceEffect),
) {
    let mut operand = |operand: &MirOperand| match operand {
        MirOperand::Copy(place) => visit(place, MirPlaceEffect::Read),
        MirOperand::Move(place) => visit(place, MirPlaceEffect::Move),
        MirOperand::Value(_)
        | MirOperand::Constant { .. }
        | MirOperand::ConstantTerm { .. }
        | MirOperand::Immediate { .. } => {}
    };

    match location {
        BodyLocation::Operation(operation) => {
            let kind = unit.operation(operation).expect("a location lies in its body").kind();

            kind.for_each_operand(&mut operand);

            match kind {
                MirOperationKind::Store { destination, .. } => visit(destination, MirPlaceEffect::Assign),
                MirOperationKind::Borrow { kind, place } => visit(place, MirPlaceEffect::Borrow(*kind)),
                _ => {}
            }
        }
        BodyLocation::Terminator(block) => {
            let terminator = unit.block(block).expect("a location lies in its body").terminator().kind();

            terminator.for_each_input(&mut operand);

            terminator.for_each_successor_edge(|successor| {
                for argument in successor.arguments() {
                    argument.for_each_operand(&mut operand);
                }
            });
        }
    }
}
