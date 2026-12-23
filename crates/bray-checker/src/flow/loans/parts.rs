use bray_ir::{
    MirOperand, MirOperationId, MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirStorageId,
    MirStorageKind, MirUnit, MirValueId,
};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};
use hashbrown::HashMap;

use super::super::facts::BodyFacts;
use super::declared::{BorrowRules, PlacedPart};
use super::model::{LoanId, LoanOrigin};
use super::places::is_shared_reference;

/// A part of an input that the declaration of a call names, as a place of the body.
#[derive(Clone, Debug)]
pub(super) struct CallPart {
    /// The part, behind the borrow that the call gets.
    pub(super) place: MirPlace,
    /// The loan of a borrow that the call makes for the part. A part behind a shared reference that the input holds
    /// gets a shared borrow of the way to that reference, which keeps the input from ending while the result reaches
    /// through it. A part behind a shared reference that the call gets has none, because nothing can change it while
    /// that reference's own borrow lasts.
    pub(super) loan: Option<LoanId>,
    /// Whether the result can keep a borrow of the part.
    pub(super) kept: bool,
    /// Whether the call can change the part.
    pub(super) written: bool,
}

/// A part of one of the body's inputs that the body's declaration names.
#[derive(Clone, Debug)]
struct BodyPart {
    position: u32,
    /// The storage of the input.
    storage: MirStorageId,
    /// The part, behind the input's borrow.
    projections: Box<[MirProjection]>,
    loan: LoanId,
    kept: bool,
    /// Whether the body's result may keep only a shared borrow of the part.
    shared: bool,
    written: bool,
}

/// The parts of inputs that declarations name, those of the calls of a body and those of the body's own inputs.
#[derive(Clone, Debug, Default)]
pub(super) struct Parts {
    calls: HashMap<(MirOperationId, u32), Box<[CallPart]>>,
    body: Box<[BodyPart]>,
}

impl Parts {
    /// Collects the parts that the rules name. `borrow` records a loan of a part with the origin, the place and the kind
    /// of the borrow, and `borrows` gives the place and the kind of each borrow operation's result.
    pub(super) fn new(
        unit: &MirUnit,
        facts: &BodyFacts,
        values: &SemanticValueStore,
        rules: &BorrowRules<'_>,
        borrows: &HashMap<MirValueId, (BorrowKind, &MirPlace)>,
        mut borrow: impl FnMut(LoanOrigin, MirPlace, BorrowKind) -> LoanId,
    ) -> Self {
        let mut calls = HashMap::<_, Vec<_>>::new();

        let stored = if rules.call_parts.is_empty() {
            HashMap::new()
        } else {
            stored_borrows(unit)
        };

        for (operation_id, parts) in rules.call_parts {
            let operation_id = *operation_id;

            let operation = unit
                .operation(operation_id)
                .expect("an operation with parts belongs to its body")
                .kind();

            for part in parts {
                let argument = operation
                    .callable_input(part.position)
                    .expect("only an operation that runs a callable has parts of inputs, and it gives every input");

                // Without a place that names the part, the call gets the whole input.
                let Some((kind, storage, mut projections, ty)) = lent_place(unit, values, borrows, &stored, argument)
                else {
                    continue;
                };

                let lent = projections.len();

                projections.extend(part.path.iter().cloned());

                let held_reference = projections[lent..]
                    .iter()
                    .position(|projection| is_shared_reference(values, projection))
                    .map(|index| lent + index);

                let (named_storage, named) = facts.move_paths().named(storage, &projections);

                let place = MirPlace::new(named_storage, named.iter().cloned(), part_type(part, ty));

                let origin = LoanOrigin::Borrow(operation_id);

                // The result keeps the part with the kind of borrow that the declaration says.
                let kind = if part.shared {
                    BorrowKind::Shared
                } else {
                    kind
                };

                let loan = if !named.iter().any(|projection| is_shared_reference(values, projection)) {
                    Some(borrow(origin, place.clone(), kind))
                } else {
                    held_reference.map(|index| {
                        let (storage, way) = facts.move_paths().named(storage, &projections[..index]);

                        let way = MirPlace::new(storage, way.iter().cloned(), projections[index].source_type());

                        borrow(origin, way, BorrowKind::Shared)
                    })
                };

                calls.entry((operation_id, part.position)).or_default().push(CallPart {
                    place,
                    loan,
                    kept: part.kept,
                    written: part.written,
                });
            }
        }

        let body = rules
            .body_parts
            .iter()
            .map(|part| {
                let (storage, input) = unit
                    .storages_with_ids()
                    .find(|(_, storage)| {
                        matches!(
                            *storage.kind(),
                            MirStorageKind::Parameter(at) | MirStorageKind::BorrowedParameter(at) if at == part.position
                        )
                    })
                    .expect("lowering places only the parts of inputs that the body has storage for");

                let (kind, mut projections, ty) = match values.type_data(input.ty()) {
                    TypeData::Borrow { kind, target } => (
                        *kind,
                        vec![MirProjection::new(
                            MirProjectionKind::Dereference,
                            input.ty(),
                            *target,
                        )],
                        *target,
                    ),
                    _ => (BorrowKind::Mutable, Vec::new(), input.ty()),
                };

                projections.extend(part.path.iter().cloned());

                let place = MirPlace::new(storage, projections.iter().cloned(), part_type(part, ty));

                BodyPart {
                    position: part.position,
                    storage,
                    projections: projections.into(),
                    loan: borrow(LoanOrigin::Lent(part.position), place, kind),
                    kept: part.kept,
                    shared: part.shared,
                    written: part.written,
                }
            })
            .collect();

        Self {
            calls: calls.into_iter().map(|(key, parts)| (key, parts.into_boxed_slice())).collect(),
            body,
        }
    }

    /// Returns the parts of an input that a call's declaration names, when it names parts of it.
    pub(super) fn of_call(&self, operation: MirOperationId, position: u32) -> Option<&[CallPart]> {
        self.calls.get(&(operation, position)).map(|parts| &**parts)
    }

    /// Returns the loan of the narrowest part of a body's input that a place lies within, when the body's declaration
    /// names parts of the input.
    pub(super) fn of_input(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<(u32, LoanId)> {
        self.body
            .iter()
            .filter(|part| {
                part.storage == storage
                    && part.projections.len() <= projections.len()
                    && part
                        .projections
                        .iter()
                        .zip(projections)
                        .all(|(part, projection)| part.kind() == projection.kind())
            })
            .max_by_key(|part| part.projections.len())
            .map(|part| (part.position, part.loan))
    }

    /// Returns whether the body's result may keep only a shared borrow of a place, because the narrowest part of a body's
    /// input that it lies within says so.
    pub(super) fn keeps_shared(&self, storage: MirStorageId, projections: &[MirProjection]) -> bool {
        self.of_input(storage, projections)
            .and_then(|(_, loan)| self.body.iter().find(|part| part.loan == loan))
            .is_some_and(|part| part.shared)
    }

    /// Returns the loan of the narrowest part of a body's input that a place lies within, when the part lies behind every
    /// reference on the way to the place.
    pub(super) fn behind(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<(u32, LoanId)> {
        let references = |projections: &[MirProjection]| {
            projections
                .iter()
                .filter(|projection| *projection.kind() == MirProjectionKind::Dereference)
                .count()
        };

        self.of_input(storage, projections).filter(|(_, loan)| {
            self.body
                .iter()
                .find(|part| part.loan == *loan)
                .is_some_and(|part| references(&part.projections) == references(projections))
        })
    }

    /// Returns the loan of each part of a body's input that the body's declaration names, with whether the body's result
    /// can keep it.
    pub(super) fn of_storage(&self, storage: MirStorageId) -> impl Iterator<Item = (LoanId, bool)> {
        self.body
            .iter()
            .filter(move |part| part.storage == storage)
            .map(|part| (part.loan, part.kept))
    }

    /// Returns whether the body's result can keep a loan of an input, and whether the body can change what it borrows,
    /// when the body's declaration names parts of the input. A loan of the whole input counts as the part with an empty
    /// path.
    pub(super) fn of_body_loan(&self, loan: LoanId, origin: LoanOrigin) -> Option<(bool, bool)> {
        if let Some(part) = self.body.iter().find(|part| part.loan == loan) {
            return Some((part.kept, part.written));
        }

        let (LoanOrigin::Lent(position) | LoanOrigin::Contents(position) | LoanOrigin::Pointer(position)) = origin
        else {
            return None;
        };

        let mut parts = self.body.iter().filter(|part| part.position == position).peekable();

        parts.peek()?;

        let whole = parts.find(|part| {
            part.projections
                .iter()
                .all(|projection| *projection.kind() == MirProjectionKind::Dereference)
        });

        Some(whole.map_or((false, false), |part| (part.kept, part.written)))
    }
}

/// Returns the type of a part whose input leads to a value of type `ty`.
fn part_type(part: &PlacedPart, ty: bray_symbols::TypeId) -> bray_symbols::TypeId {
    part.path.last().map_or(ty, MirProjection::result_type)
}

/// Returns the borrow value that lowering stores in each temporary that it stores exactly once, as a whole.
fn stored_borrows(unit: &MirUnit) -> HashMap<MirStorageId, Option<MirValueId>> {
    let mut stored = HashMap::new();

    for operation in unit.operations() {
        let MirOperationKind::Store { destination, value, .. } = operation.kind() else {
            continue;
        };

        let is_temporary = unit
            .storage(destination.storage())
            .is_some_and(|storage| *storage.kind() == MirStorageKind::Temporary);

        if !is_temporary {
            continue;
        }

        let value = match value {
            MirOperand::Value(value) if destination.projections().is_empty() => Some(*value),
            _ => None,
        };

        stored
            .entry(destination.storage())
            .and_modify(|stored| *stored = None)
            .or_insert(value);
    }

    stored
}

/// Returns the place behind the borrow that an operand of a call is, as a storage and the projections into it, with the
/// kind of the borrow and the type of the place, when the body can name it.
///
/// A borrow that lowering makes to pass a reference on, and keeps in a temporary until the call, stands for the place it
/// borrows. A part lies there, not behind the temporary.
fn lent_place(
    unit: &MirUnit,
    values: &SemanticValueStore,
    borrows: &HashMap<MirValueId, (BorrowKind, &MirPlace)>,
    stored: &HashMap<MirStorageId, Option<MirValueId>>,
    operand: &MirOperand,
) -> Option<(BorrowKind, MirStorageId, Vec<MirProjection>, bray_symbols::TypeId)> {
    let borrowed = |value| {
        borrows.get(value).map(|(kind, place): &(BorrowKind, &MirPlace)| {
            (*kind, place.storage(), place.projections().to_vec(), place.ty())
        })
    };

    match operand {
        MirOperand::Value(value) => borrowed(value),
        MirOperand::Copy(place) | MirOperand::Move(place)
            if place.projections().is_empty()
                && unit
                    .storage(place.storage())
                    .is_some_and(|storage| *storage.kind() == MirStorageKind::Temporary) =>
        {
            stored.get(&place.storage()).copied().flatten().as_ref().and_then(borrowed)
        }
        MirOperand::Copy(place) | MirOperand::Move(place) => match values.type_data(place.ty()) {
            TypeData::Borrow { kind, target } => {
                let mut projections = place.projections().to_vec();

                projections.push(MirProjection::new(MirProjectionKind::Dereference, place.ty(), *target));

                Some((*kind, place.storage(), projections, *target))
            }
            _ => None,
        },
        _ => None,
    }
}
