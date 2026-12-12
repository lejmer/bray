use std::collections::{BTreeMap, BTreeSet};

use bray_symbols::TypeId;

use super::super::local_id_remap::{MirLocalIdMapping, remap_operation, remap_terminator};
use super::mapping::{LocalIds, copy_unit_layout, predict_results};
use crate::{
    MirBlockId, MirCapacityError, MirCleanupCollection, MirCleanupPhase, MirEdge, MirOperand, MirOperationKind,
    MirPlace, MirStorageId, MirStorageKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
};

/// Appends the cleanup of a destructor's receiver to the owner that ran the destructor's body, and returns the block
/// where it starts.
///
/// `places` names the owner's places for the receiver and for the record the body borrowed. The cleanup reports to the
/// owner's `collection` and continues at `completed`. Its ordinary blocks continue `region`, the kind of the block that
/// enters them. The destructor is compiled once for both dispositions, so its tail ends the receiver's parts the
/// ordinary way. When the receiver is abandoned, `abandoned` is the disposition argument that its parts are destroyed
/// with instead.
#[expect(
    clippy::too_many_arguments,
    reason = "the receiver's cleanup joins its unit, substitutions and places with the owner's collection and exit"
)]
pub fn append_cleanup_continuation(
    builder: &mut MirUnitBuilder,
    unit: &MirUnit,
    concrete_types: &BTreeMap<TypeId, TypeId>,
    callables: &BTreeMap<crate::MirCallableReference, crate::MirCallableReference>,
    places: BTreeMap<MirStorageId, MirPlace>,
    abandoned: Option<&MirOperand>,
    collection: &MirCleanupCollection,
    completed: MirBlockId,
    region: crate::MirBlockKind,
) -> Result<MirBlockId, MirCapacityError> {
    builder.retain_checked_sources();

    let continuation = unit
        .cleanup_continuation()
        .expect("the destructor leaves its receiver to its owner");

    let blocks = crate::reachable_blocks(unit, [continuation.tail()], &BTreeMap::new());
    let mut ids = LocalIds::new(unit, concrete_types);

    ids.places = places;
    ids.callables = Some(callables);

    let mut storage = BTreeSet::new();

    for id in &blocks {
        let block = unit.block(*id).expect("selected tail block exists");

        for operation in block.operations() {
            crate::for_each_operation_storage(
                unit.operation(*operation).expect("tail operation exists").kind(),
                |id| {
                    storage.insert(id);
                },
            );
        }

        crate::for_each_terminator_storage(block.terminator().kind(), |id| {
            storage.insert(id);
        });
    }

    copy_unit_layout(
        unit,
        &mut ids,
        builder,
        blocks
            .iter()
            .map(|id| (*id, unit.block(*id).expect("selected tail block exists"))),
        storage
            .into_iter()
            .map(|id| (id, unit.storage(id).expect("tail storage exists"))),
        |kind| {
            assert!(
                !matches!(kind, MirStorageKind::Parameter(_) | MirStorageKind::BorrowedParameter(_)),
                "receiver tail parameters must be supplied by their caller"
            );

            kind.clone()
        },
        region,
    )?;

    let mut next_value = builder.value_count();

    predict_results(unit, &mut ids, blocks.iter().copied(), None, &mut next_value, completed.unit())?;

    for id in &blocks {
        let block = unit.block(*id).expect("tail block exists");

        for operation in block.operations() {
            let operation = unit.operation(*operation).expect("tail operation exists");
            let mut kind = operation.kind().clone();

            remap_operation(&mut kind, &ids);

            if let Some(abandoned) = abandoned
                && ends_receiver(operation.kind(), continuation.receiver())
            {
                kind = abandoned_end(kind, abandoned);
            }

            if let Some(slot) = kind.cleanup_collection_slot() {
                *slot = Some(Box::new(collection.clone()));
            }

            let result = operation
                .result()
                .map(|value| ids.ty(unit.value(value).expect("tail result exists").ty()));

            let actual = builder.push_operation(ids.block(*id), operation.source().clone(), kind, result)?;

            assert_eq!(
                actual.result(),
                operation.result().map(|value| ids.value(value)),
                "tail SSA allocation order is stable"
            );
        }

        let mut terminal = block.terminator().kind().clone();

        remap_terminator(&mut terminal, &ids);

        if terminal.leaves_unit() {
            assert!(
                matches!(terminal, MirTerminatorKind::Return { value: None, report: None }),
                "the cleanup of a receiver reports through its owner's collection: {terminal:?}"
            );

            terminal = MirTerminatorKind::Goto(MirEdge::new(completed, []));
        }

        builder.set_terminator(ids.block(*id), block.terminator().source().clone(), terminal);
    }

    Ok(ids.block(continuation.tail()))
}

/// Returns whether an operation ends the receiver or a part of it.
fn ends_receiver(operation: &MirOperationKind, receiver: MirStorageId) -> bool {
    match operation {
        MirOperationKind::Cleanup {
            phase: MirCleanupPhase::LifecycleResolution, place, ..
        }
        | MirOperationKind::Destroy { place, .. } => place.storage() == receiver,
        _ => false,
    }
}

/// Returns the destruction that ends an abandoned value in place of its ordinary end.
fn abandoned_end(end: MirOperationKind, abandoned: &MirOperand) -> MirOperationKind {
    match end {
        MirOperationKind::Cleanup { place, collection, .. } | MirOperationKind::Destroy { place, collection, .. } => {
            MirOperationKind::Destroy {
                place,
                collection,
                abandoned: Some(abandoned.clone()),
            }
        }
        other => panic!("{other:?} doesn't end a value"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bray_mir_construction::MirConstructionCapability;

    use super::append_cleanup_continuation;
    use crate::test_support::{test_target, test_type};
    use crate::{
        MirBlockKind, MirCleanupCollection, MirCleanupContinuation, MirImmediateValue, MirOperand, MirOperationKind,
        MirPlace, MirSourceAnchor, MirStorageKind, MirTerminatorKind, MirUnitBuilder, MirUnitKind,
    };

    const RETURN: MirTerminatorKind = MirTerminatorKind::Return { value: None, report: None };

    #[test]
    fn only_the_receiver_of_an_abandoned_value_is_destroyed_as_abandoned() {
        let ty = test_type();
        let bound = bray_testing::test_bound_unit(61);
        let source = MirSourceAnchor::from(bound.key().source());

        let builder = || {
            MirUnitBuilder::for_bound(
                MirConstructionCapability::obtain(),
                bound.identity(),
                MirUnitKind::Synchronous,
                test_target(),
            )
        };

        let mut destructor = builder();

        let [receiver, local] = [MirStorageKind::BorrowedParameter(0), MirStorageKind::Local]
            .map(|kind| destructor.push_storage(source.clone(), kind, ty).expect("storage fits"));

        let [entry, tail] = std::array::from_fn(|_| {
            destructor
                .push_block(source.clone(), MirBlockKind::Ordinary)
                .expect("block fits")
        });

        destructor.set_terminator(entry, source.clone(), RETURN);

        for storage in [receiver, local] {
            let place = MirPlace::new(storage, [], ty);

            destructor
                .push_operation(
                    tail,
                    source.clone(),
                    MirOperationKind::Destroy { place, collection: None, abandoned: None },
                    None,
                )
                .expect("operation fits");
        }

        destructor.set_terminator(tail, source.clone(), RETURN);

        destructor.set_cleanup_continuation(Some(MirCleanupContinuation::new(receiver, tail)));

        let destructor = destructor.finish(entry);

        let abandoned = MirOperand::Immediate { value: MirImmediateValue::Boolean(true), ty };

        for argument in [None, Some(&abandoned)] {
            let mut owner = builder();

            let [value, state, report] = std::array::from_fn(|_| {
                owner
                    .push_storage(source.clone(), MirStorageKind::Local, ty)
                    .expect("storage fits")
            });

            let collection = MirCleanupCollection::new(MirPlace::new(state, [], ty), MirPlace::new(report, [], ty));

            let next = owner.push_block(source.clone(), MirBlockKind::Ordinary).expect("block fits");

            let entry = append_cleanup_continuation(
                &mut owner,
                &destructor,
                &BTreeMap::new(),
                &BTreeMap::new(),
                BTreeMap::from([(receiver, MirPlace::new(value, [], ty))]),
                argument,
                &collection,
                next,
                MirBlockKind::Ordinary,
            )
            .expect("the cleanup fits");

            owner.set_terminator(next, source.clone(), RETURN);

            let owner = owner.finish(entry);

            let ends = owner
                .operations()
                .iter()
                .map(|operation| match operation.kind() {
                    MirOperationKind::Destroy { place, abandoned, collection: reported } => {
                        assert_eq!(reported.as_deref(), Some(&collection), "the cleanup reports to the owner");

                        (place.storage() == value, abandoned.as_ref())
                    }
                    other => panic!("only destructions were appended: {other:?}"),
                })
                .collect::<Vec<_>>();

            assert_eq!(ends, [(true, argument), (false, None)]);
        }
    }
}
