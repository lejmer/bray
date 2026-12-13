use std::collections::BTreeMap;

use bray_bound_tree::{BoundSourceAnchor, StorageAccessId};
use bray_ir::{
    MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPatternPredicate, MirPlace, MirPlaceEffect,
    MirProjection, MirSourceAnchor, MirStorageId, MirUnit,
};
use bray_symbols::{SemanticValueStoreError, UnionVariantSymbolId};

use super::conflicts::loan_conflicts;
use super::dataflow::{BodyLocation, ForwardResults, solve_forward};
use super::facts::BodyFacts;
use super::initialization::{InitializationAnalysis, InitializationState};
use super::loans::{BodyLoans, LoanOrigin};
use super::moves::missing_values;
use super::obligations::Obligations;

/// Which parts of a body's storage hold a value and who holds each borrow, at every point of the body.
pub struct BodyOwnership<'body> {
    pub(super) unit: &'body MirUnit,
    pub(super) facts: &'body BodyFacts,
    pub(super) initialized: ForwardResults<InitializationState>,
    pub(super) loans: &'body BodyLoans<'body>,
}

impl<'body> BodyOwnership<'body> {
    /// Solves the ownership of one body, given its loans.
    pub fn new(unit: &'body MirUnit, facts: &'body BodyFacts, loans: &'body BodyLoans<'body>) -> Self {
        Self {
            unit,
            facts,
            initialized: solve_forward(unit, facts, &InitializationAnalysis::new(unit, facts)),
            loans,
        }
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
    /// These borrows are still in use.
    Borrowed(Box<[RejectionOrigin]>),
    /// The union may hold another variant than the one that the access reaches into.
    InactivePayload,
}

/// The earlier operation that makes a body reject an access.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RejectionOrigin {
    /// A planned access of the body.
    Access(StorageAccessId),
    /// A construct of the body's source.
    Source(BoundSourceAnchor),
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
        initialized,
        loans: BodyLoans { loans, held },
    } = ownership;

    let mut rejected = BTreeMap::new();

    for access in inactive_payloads(unit, facts, obligations)? {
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
            reason: AccessRejection::Moved(
                missing
                    .moves
                    .iter()
                    .filter_map(|moved| {
                        planned_access(unit, moved.location, moved.storage, &moved.projections)
                            .map(RejectionOrigin::Access)
                            .or_else(|| source(unit, moved.location).map(RejectionOrigin::Source))
                    })
                    .collect(),
            ),
        });
    }

    let mut borrowed = BTreeMap::<_, (MirPlaceEffect, Vec<MirOperationId>)>::new();

    // A cleanup of what its owner holds may read every borrow in it.
    for conflict in loan_conflicts(unit, facts, loans, held, &|_| true) {
        // Only the end of a scope or of a replaced value ends a value here. Neither is an access of the program.
        if conflict.effect == MirPlaceEffect::End {
            continue;
        }

        let LoanOrigin::Borrow(borrow) = loans.loan(conflict.loan).origin() else {
            panic!(
                "an access only conflicts with a borrow of the body, not with {:?}",
                conflict.loan
            );
        };

        if let Some(access) = planned_access(unit, conflict.location, conflict.storage, &conflict.projections) {
            borrowed
                .entry(access)
                .or_insert_with(|| (conflict.effect, Vec::new()))
                .1
                .push(borrow);
        }
    }

    for (access, (effect, mut borrows)) in borrowed {
        borrows.sort_unstable();
        borrows.dedup();

        let origins = borrows
            .into_iter()
            .filter_map(|borrow| source(unit, BodyLocation::Operation(borrow)).map(RejectionOrigin::Source))
            .collect();

        rejected.entry(access).or_insert_with(|| RejectedAccess {
            access,
            effect,
            reason: AccessRejection::Borrowed(origins),
        });
    }

    Ok(rejected.into_values().collect())
}

/// Returns whether the program reaches into the payload of a union, which needs a proof of the active variant.
pub fn accesses_union_payload(unit: &MirUnit) -> bool {
    unit.blocks_with_ids()
        .flat_map(|(block, _)| locations(unit, block))
        .any(|location| {
            let mut found = false;

            for_each_planned_place(unit, location, |place, _| found |= planned_payload(place).is_some());

            found
        })
}

/// Finds the accesses into a union's payload where the union isn't known to hold that variant.
fn inactive_payloads(
    unit: &MirUnit,
    facts: &BodyFacts,
    obligations: &Obligations<'_>,
) -> Result<Vec<RejectedAccess>, SemanticValueStoreError> {
    let mut inactive = Vec::new();

    for block in facts.order() {
        for location in locations(unit, *block) {
            let mut accesses = Vec::new();

            for_each_planned_place(unit, location, |place, effect| {
                if let Some(access) = planned_payload(place) {
                    accesses.push((access, place.clone(), effect));
                }
            });

            for (access, place, effect) in accesses {
                if !payload_is_active(obligations, location, &place)? {
                    inactive.push(RejectedAccess {
                        access,
                        effect,
                        reason: AccessRejection::InactivePayload,
                    });
                }
            }
        }
    }

    Ok(inactive)
}

fn payload_is_active(
    obligations: &Obligations<'_>,
    location: BodyLocation,
    place: &MirPlace,
) -> Result<bool, SemanticValueStoreError> {
    for (depth, projection) in place.projections().iter().enumerate() {
        let Some(variant) = active_variant(projection) else {
            continue;
        };

        let union = MirPlace::new(
            place.storage(),
            place.projections()[..depth].iter().cloned(),
            projection.source_type(),
        );

        if !obligations.holds_variant(location, &union, variant)? {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Returns the planned access of a place inside the payload of a union.
fn planned_payload(place: &MirPlace) -> Option<StorageAccessId> {
    place.access().filter(|_| {
        place
            .projections()
            .iter()
            .any(|projection| active_variant(projection).is_some())
    })
}

/// Returns the operations of a block and its terminator, in execution order.
fn locations(unit: &MirUnit, block: MirBlockId) -> impl Iterator<Item = BodyLocation> {
    unit.block(block)
        .expect("a checked block belongs to its body")
        .operations()
        .iter()
        .map(|operation| BodyLocation::Operation(*operation))
        .chain([BodyLocation::Terminator(block)])
}

fn active_variant(projection: &MirProjection) -> Option<UnionVariantSymbolId> {
    match projection.kind().required_pattern() {
        Some(MirPatternPredicate::ActiveUnionVariant(variant)) => Some(variant),
        _ => None,
    }
}

/// Returns the source construct of a location, in a body that has source.
pub(super) fn source(unit: &MirUnit, location: BodyLocation) -> Option<BoundSourceAnchor> {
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

/// Returns the planned access with which a location reaches a place.
fn planned_access(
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

/// Visits the places that the program itself can name at a location: the operands, what an operation borrows and where
/// it stores its result.
fn for_each_planned_place(unit: &MirUnit, location: BodyLocation, mut visit: impl FnMut(&MirPlace, MirPlaceEffect)) {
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
