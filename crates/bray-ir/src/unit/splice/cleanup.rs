use std::collections::{BTreeMap, BTreeSet};

use bray_symbols::TypeId;

use super::super::local_id_remap::{MirLocalIdMapping, remap_operation, remap_terminator};
use super::mapping::{LocalIds, copy_unit_layout, predict_results};
use crate::{
    MirBlockId, MirCapacityError, MirCleanupPhase, MirEdge, MirOperand, MirOperationKind, MirPlace, MirStorageId,
    MirStorageKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
};

/// Appends the cleanup of a destructor's receiver to the owner that ran the destructor's body, and returns where each
/// value of the entry selector continues.
///
/// `places` names the owner's places for the receiver and for the record the body borrowed. The failure exits take one
/// report. The tail's ordinary blocks continue `region`, the kind of the block that enters them. The destructor is
/// compiled once for both dispositions, so its tail ends the receiver's parts the ordinary way. When the receiver is
/// abandoned, `abandoned` is the disposition argument that its parts are destroyed with instead.
#[expect(
    clippy::too_many_arguments,
    reason = "the receiver boundary retains its unit, disposition, substitutions and existing outcome exits"
)]
pub fn append_cleanup_continuation(
    builder: &mut MirUnitBuilder,
    unit: &MirUnit,
    concrete_types: &BTreeMap<TypeId, TypeId>,
    callables: &BTreeMap<crate::MirCallableReference, crate::MirCallableReference>,
    places: BTreeMap<MirStorageId, MirPlace>,
    abandoned: Option<&MirOperand>,
    completed: MirEdge,
    panicked: MirBlockId,
    cancelled: MirBlockId,
    retention: Option<&std::sync::Arc<crate::MirFrameRetention>>,
    region: crate::MirBlockKind,
) -> Result<BTreeMap<u32, MirBlockId>, MirCapacityError> {
    builder.retain_checked_sources();

    let descriptor = unit
        .cleanup_continuation()
        .expect("a destructor that borrows a record hands over its receiver");

    let handoffs = descriptor.handoffs();
    let body = crate::reachable_blocks(unit, [unit.entry()], &BTreeMap::new());

    // The body can leave only through an entry it reaches without passing another entry's tail.
    let entered = descriptor
        .entries()
        .iter()
        .zip(1_u32..)
        .filter(|(entry, _)| body.contains(&entry.handoff()))
        .map(|(entry, number)| (number, entry.tail()))
        .collect::<Vec<_>>();

    let blocks = crate::reachable_blocks(unit, entered.iter().map(|(_, tail)| *tail), &handoffs);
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

    let output_unit = completed.target().unit();
    let mut next_value = builder.value_count();

    predict_results(unit, &mut ids, blocks.iter().copied(), None, &mut next_value, output_unit)?;

    for id in &blocks {
        let block = unit.block(*id).expect("tail block exists");

        for operation in block.operations() {
            let operation = unit.operation(*operation).expect("tail operation exists");

            // Appended handoffs are direct edges. Only the shared body publishes a selector.
            if matches!(operation.kind(), MirOperationKind::Store { destination, .. } if Some(destination) == descriptor.selector())
            {
                continue;
            }

            let mut kind = operation.kind().clone();

            remap_operation(&mut kind, &ids);

            if let Some(abandoned) = abandoned
                && ends_receiver(operation.kind(), descriptor.receiver())
            {
                kind = abandoned_end(kind, abandoned);
            }

            if let Some(Some(collection)) = kind.cleanup_collection_slot() {
                collection.retention = retention.cloned();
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

        let terminal = if let Some(next) = handoffs.get(id) {
            MirTerminatorKind::Goto(MirEdge::new(ids.block(next[0]), []))
        } else {
            match terminal {
                MirTerminatorKind::Return { value: None, report } => {
                    let edge = if let Some(report) = report {
                        assert_eq!(
                            completed.arguments().len(),
                            1,
                            "a report-producing receiver tail requires its caller's report destination"
                        );

                        MirEdge::new(completed.target(), [report])
                    } else {
                        completed.clone()
                    };

                    MirTerminatorKind::Goto(edge)
                }
                MirTerminatorKind::PropagatePanic { report, .. } => {
                    MirTerminatorKind::Goto(MirEdge::new(panicked, [report]))
                }
                MirTerminatorKind::PropagateCancellation { report, .. } => {
                    MirTerminatorKind::Goto(MirEdge::new(cancelled, [report]))
                }
                other => other,
            }
        };

        builder.set_terminator(ids.block(*id), block.terminator().source().clone(), terminal);
    }

    Ok(entered.into_iter().map(|(number, tail)| (number, ids.block(tail))).collect())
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
        MirBlockKind, MirCleanupContinuation, MirCleanupEntry, MirEdge, MirImmediateValue, MirOperand,
        MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind, MirTerminatorKind, MirUnitBuilder, MirUnitKind,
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

        let [handoff, tail] = std::array::from_fn(|_| {
            destructor
                .push_block(source.clone(), MirBlockKind::Ordinary)
                .expect("block fits")
        });

        destructor.set_terminator(handoff, source.clone(), RETURN);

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

        destructor.set_cleanup_continuation(Some(MirCleanupContinuation::new(
            receiver,
            [MirCleanupEntry::new(handoff, tail)],
        )));

        let destructor = destructor.finish(handoff);

        let abandoned = MirOperand::Immediate { value: MirImmediateValue::Boolean(true), ty };

        for argument in [None, Some(&abandoned)] {
            let mut owner = builder();

            let value = owner
                .push_storage(source.clone(), MirStorageKind::Local, ty)
                .expect("storage fits");

            let next = owner.push_block(source.clone(), MirBlockKind::Ordinary).expect("block fits");

            let entries = append_cleanup_continuation(
                &mut owner,
                &destructor,
                &BTreeMap::new(),
                &BTreeMap::new(),
                BTreeMap::from([(receiver, MirPlace::new(value, [], ty))]),
                argument,
                MirEdge::new(next, []),
                next,
                next,
                None,
                MirBlockKind::Ordinary,
            )
            .expect("the cleanup fits");

            owner.set_terminator(next, source.clone(), RETURN);

            let owner = owner.finish(entries[&1]);

            let ends = owner
                .operations()
                .iter()
                .map(|operation| match operation.kind() {
                    MirOperationKind::Destroy { place, abandoned, .. } => {
                        (place.storage() == value, abandoned.as_ref())
                    }
                    other => panic!("only destructions were appended: {other:?}"),
                })
                .collect::<Vec<_>>();

            assert_eq!(ends, [(true, argument), (false, None)]);
        }
    }
}
