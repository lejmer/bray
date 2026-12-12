use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{MirBlockId, MirPlace, MirProjectionKind, MirStorageId, MirStorageKind, MirUnit, MirUnitBuilder};
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};

use crate::lowering::LoweringError;

/// Lays out the record in which the owner of a destructor's receiver keeps what the body shares with the receiver's
/// cleanup.
///
/// The owner runs that cleanup after the body ends, so every storage both of them use moves into the record, which the
/// body borrows as its second parameter. Nothing else the cleanup needs stays behind in the body: a destructor can't
/// put a new owner into its receiver, and stored values hold no plain borrows, so the receiver never reaches a local
/// that its cleanup doesn't name.
///
/// A body that shares nothing has no record, and a receiver whose cleanup does nothing has no continuation. A unit that
/// leaves no receiver to its owner stays as it is.
///
/// # Errors
///
/// Returns an error when a type can't be interned or the unit does not fit its identity spaces.
pub fn lay_out_receiver_record(unit: MirUnit, values: &SemanticValueStore) -> Result<MirUnit, LoweringError> {
    let Some(continuation) = unit.cleanup_continuation().copied() else {
        return Ok(unit);
    };

    let body = bray_ir::reachable_blocks(&unit, [unit.entry()], &BTreeMap::new());
    let tail = bray_ir::reachable_blocks(&unit, [continuation.tail()], &BTreeMap::new());

    let ends_nothing = tail
        .iter()
        .all(|id| unit.block(*id).expect("reachable block exists").operations().is_empty());

    let never_ends = unit.receiver_handoffs().is_empty();

    let mut builder = MirUnitBuilder::for_expansion(MirConstructionCapability::obtain(), &unit);

    if ends_nothing || never_ends {
        builder.set_cleanup_continuation(None);

        return reconstructed(builder, unit.entry());
    }

    let shared = owned_storage(&unit, &body)
        .intersection(&owned_storage(&unit, &tail))
        .copied()
        .collect::<Vec<_>>();

    if shared.is_empty() {
        return Ok(unit);
    }

    let source = unit
        .storage(continuation.receiver())
        .expect("a destructor has storage for its receiver")
        .source();

    let fields = shared.iter().map(|storage| builder.storage_type(*storage)).collect();
    let tuple = values.intern_type(TypeData::Tuple(fields))?;

    let pointer = values.intern_type(TypeData::Borrow { kind: BorrowKind::Mutable, target: tuple })?;

    let parameter = builder.push_storage(source.clone(), MirStorageKind::Parameter(1), pointer)?;
    let record = MirPlace::new(parameter, [], pointer).project(MirProjectionKind::Dereference, tuple);

    let places = shared
        .into_iter()
        .zip(0_u32..)
        .map(|(storage, field)| {
            (
                storage,
                record.project(MirProjectionKind::TupleField(field), builder.storage_type(storage)),
            )
        })
        .collect::<BTreeMap<_, _>>();

    builder.substitute_places(&places);
    builder.set_cleanup_continuation(Some(continuation.with_record(Some(parameter))));

    reconstructed(builder, unit.entry())
}

/// Finishes a unit without the storages and blocks it no longer uses.
fn reconstructed(builder: MirUnitBuilder, entry: MirBlockId) -> Result<MirUnit, LoweringError> {
    let (unit, _) = bray_ir::reconstruct_reachable(MirConstructionCapability::obtain(), &builder.finish(entry))?;

    if let Err(error) = unit.validate() {
        panic!(
            "the record of a destructor's owner leaves invalid MIR for {:?}: {error}",
            unit.key()
        );
    }

    Ok(unit)
}

/// Returns the storages that a destructor owns and some of its blocks use.
fn owned_storage(unit: &MirUnit, blocks: &BTreeSet<MirBlockId>) -> BTreeSet<MirStorageId> {
    let mut storages = BTreeSet::new();

    for id in blocks {
        let block = unit.block(*id).expect("reachable block exists");

        for operation in block.operations() {
            bray_ir::for_each_operation_storage(
                unit.operation(*operation).expect("block operation exists").kind(),
                |id| {
                    storages.insert(id);
                },
            );
        }

        bray_ir::for_each_terminator_storage(block.terminator().kind(), |id| {
            storages.insert(id);
        });
    }

    storages.retain(|id| {
        !matches!(
            unit.storage(*id).expect("referenced storage exists").kind(),
            MirStorageKind::BorrowedParameter(0) | MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_)
        )
    });

    storages
}
