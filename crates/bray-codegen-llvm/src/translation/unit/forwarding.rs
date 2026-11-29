use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirStorageId,
    MirStoreKind, MirTerminatorKind, MirUnit,
};

/// Call failure reports that their routes take straight into the storage that
/// first receives them, so the intermediate report storage is never written.
#[derive(Default)]
pub(super) struct ForwardedReports {
    destinations: BTreeMap<MirBlockId, MirPlace>,
    moves: BTreeSet<MirOperationId>,
}

impl ForwardedReports {
    /// Returns the destination a failure route into `target` takes its report into.
    pub(super) fn destination(&self, target: MirBlockId) -> Option<&MirPlace> {
        self.destinations.get(&target)
    }

    /// Returns whether a move is already performed by its failure route.
    pub(super) fn is_forwarded(&self, operation: MirOperationId) -> bool {
        self.moves.contains(&operation)
    }
}

/// Finds failure edges whose single-predecessor target initializes another storage by
/// moving the otherwise unused edge report.
pub(super) fn forwarded_reports(unit: &MirUnit) -> ForwardedReports {
    let mut predecessors = BTreeMap::<MirBlockId, usize>::new();
    let mut references = BTreeMap::<MirStorageId, usize>::new();

    for block in unit.blocks() {
        block
            .terminator()
            .kind()
            .for_each_successor(|successor| *predecessors.entry(successor).or_default() += 1);

        bray_ir::for_each_terminator_storage(block.terminator().kind(), |storage| {
            *references.entry(storage).or_default() += 1;
        });

        for operation in block.operations() {
            let operation = unit
                .operation(*operation)
                .expect("MIR block retains its operations");

            bray_ir::for_each_operation_storage(operation.kind(), |storage| {
                *references.entry(storage).or_default() += 1;
            });
        }
    }

    let mut forwarded = ForwardedReports::default();

    for block in unit.blocks() {
        let MirTerminatorKind::CheckCallOutcome {
            panicked,
            cancelled,
            completed_report,
            ..
        } = block.terminator().kind()
        else {
            continue;
        };

        let report = panicked.report();

        if !report.projections().is_empty()
            || cancelled.report() != report
            || completed_report.as_ref().is_some_and(|completed| completed.storage() == report.storage())
        {
            continue;
        }

        let mut candidates = Vec::new();
        let mut terminator_references = 0;

        bray_ir::for_each_terminator_storage(block.terminator().kind(), |storage| {
            terminator_references += usize::from(storage == report.storage());
        });

        for target in [panicked.target(), cancelled.target()] {
            if super::edge::empty_unreachable_target(unit, target)
                || candidates.iter().any(|(existing, _, _)| *existing == target)
            {
                continue;
            }

            let Some((operation, destination)) =
                (predecessors.get(&target) == Some(&1) && target != unit.entry())
                    .then(|| first_report_move(unit, target, report))
                    .flatten()
            else {
                candidates.clear();

                break;
            };

            candidates.push((target, operation, destination));
        }

        // Each forwarded move is the edge report's only other reference.
        let expected = terminator_references + candidates.len();

        if candidates.is_empty() || references.get(&report.storage()) != Some(&expected) {
            continue;
        }

        for (target, operation, destination) in candidates {
            forwarded.destinations.insert(target, destination);
            forwarded.moves.insert(operation);
        }
    }

    forwarded
}

fn first_report_move(
    unit: &MirUnit,
    target: MirBlockId,
    report: &MirPlace,
) -> Option<(MirOperationId, MirPlace)> {
    let block = unit.block(target)?;

    if !block.parameters().is_empty() {
        return None;
    }

    let mut earlier = BTreeSet::new();

    for id in block.operations() {
        let operation = unit
            .operation(*id)
            .expect("MIR block retains its operations");

        let mut storages = BTreeSet::new();

        bray_ir::for_each_operation_storage(operation.kind(), |storage| {
            storages.insert(storage);
        });

        if !storages.contains(&report.storage()) {
            earlier.extend(storages);

            continue;
        }

        let MirOperationKind::Store {
            kind: MirStoreKind::Initialize,
            destination,
            value: MirOperand::Move(moved),
        } = operation.kind()
        else {
            return None;
        };

        // Earlier operations run after the route takes the report, so they must not see the destination.
        return (moved == report
            && destination.projections().is_empty()
            && destination.storage() != report.storage()
            && destination.ty() == report.ty()
            && !earlier.contains(&destination.storage()))
        .then(|| (*id, destination.clone()));
    }

    None
}

#[cfg(test)]
mod tests {
    use bray_ir::{
        MirBlockId, MirBlockKind, MirCallFailureEdge, MirEdge, MirOperand, MirOperationKind,
        MirPlace, MirRuntimeReference, MirSourceAnchor, MirStorageKind, MirStoreKind,
        MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind,
    };
    use bray_runtime_interface::RuntimeAbiRole;

    use super::forwarded_reports;

    struct Fixture {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        entry: MirBlockId,
        panicked: MirBlockId,
        report: MirPlace,
        primary: MirPlace,
    }

    /// A checked call whose panic route moves its report into a primary slot and propagates it.
    fn fixture() -> Fixture {
        let bound = bray_testing::test_bound_unit(612);
        let source = MirSourceAnchor::from(bound.key().source());
        let target = bray_testing::test_mir_target();
        let runtime = target.runtime_abi();
        let mut builder = MirUnitBuilder::for_bound(bound.identity(), MirUnitKind::Synchronous, target);

        let [entry, completed, panicked, cancelled] = std::array::from_fn(|_| {
            builder
                .push_block(source.clone(), MirBlockKind::Ordinary)
                .expect("fixture block must fit its identity space")
        });

        let ty = bray_testing::test_mir_type();

        let [report, primary] = std::array::from_fn(|_| {
            let storage = builder
                .push_storage(source.clone(), MirStorageKind::Temporary, ty)
                .expect("fixture storage must fit its identity space");

            MirPlace::new(storage, [], ty)
        });

        builder
            .push_operation(
                entry,
                source.clone(),
                MirOperationKind::AdmitOutgoing {
                    owner: bray_ir::MirOutgoingOwner::Value(ty),
                    runtime: MirRuntimeReference::new(RuntimeAbiRole::OutgoingAdmission, runtime),
                },
                None,
            )
            .expect("fixture operation must fit its identity space");

        builder
            .push_operation(
                panicked,
                source.clone(),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: primary.clone(),
                    value: MirOperand::Move(report.clone()),
                },
                None,
            )
            .expect("fixture operation must fit its identity space");

        let propagation = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, runtime);

        let terminators = [
            (
                entry,
                MirTerminatorKind::CheckCallOutcome {
                    completed: MirEdge::new(completed, []),
                    panicked: MirCallFailureEdge::new(panicked, report.clone()),
                    cancelled: MirCallFailureEdge::new(cancelled, report.clone()),
                    completed_report: None,
                },
            ),
            (completed, MirTerminatorKind::Return { value: None, report: None }),
            (
                panicked,
                MirTerminatorKind::PropagatePanic {
                    report: MirOperand::Move(primary.clone()),
                    runtime: propagation,
                },
            ),
            (cancelled, MirTerminatorKind::Unreachable),
        ];

        for (block, terminator) in terminators {
            builder.set_terminator(block, source.clone(), terminator);
        }

        Fixture { builder, source, entry, panicked, report, primary }
    }

    fn forwarded(unit: &MirUnit, panicked: MirBlockId) -> Option<MirPlace> {
        forwarded_reports(unit).destination(panicked).cloned()
    }

    #[test]
    fn failure_routes_take_reports_into_their_first_destination() {
        let Fixture { builder, entry, panicked, primary, .. } = fixture();

        let unit = builder.finish(entry);
        let reports = forwarded_reports(&unit);

        assert_eq!(reports.destination(panicked), Some(&primary));

        let moved = unit
            .block(panicked)
            .and_then(|block| block.operations().first())
            .copied()
            .expect("the panic route retains its move");

        assert!(reports.is_forwarded(moved));
    }

    #[test]
    fn reports_with_other_readers_keep_their_storage() {
        let Fixture { mut builder, source, entry, panicked, report, .. } = fixture();

        let other = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, report.ty())
            .expect("fixture storage must fit its identity space");

        builder
            .push_operation(
                panicked,
                source,
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: MirPlace::new(other, [], report.ty()),
                    value: MirOperand::Move(report),
                },
                None,
            )
            .expect("fixture operation must fit its identity space");

        let unit = builder.finish(entry);

        assert_eq!(forwarded(&unit, panicked), None);
    }

    #[test]
    fn shared_failure_targets_keep_their_storage() {
        let Fixture { mut builder, source, entry, panicked, .. } = fixture();

        let shared = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        builder.set_terminator(shared, source, MirTerminatorKind::Goto(MirEdge::new(panicked, [])));

        let unit = builder.finish(entry);

        assert_eq!(forwarded(&unit, panicked), None);
    }

    #[test]
    fn destination_readers_on_other_paths_keep_forwarding() {
        let Fixture { mut builder, source, entry, panicked, report, primary } = fixture();

        let unit = {
            let earlier = builder
                .push_storage(source.clone(), MirStorageKind::Temporary, report.ty())
                .expect("fixture storage must fit its identity space");

            let reader = builder
                .push_block(source.clone(), MirBlockKind::Ordinary)
                .expect("fixture block must fit its identity space");

            builder
                .push_operation(
                    reader,
                    source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: MirPlace::new(earlier, [], report.ty()),
                        value: MirOperand::Move(primary.clone()),
                    },
                    None,
                )
                .expect("fixture operation must fit its identity space");

            builder.set_terminator(reader, source, MirTerminatorKind::Unreachable);

            builder.finish(entry)
        };

        // A reader elsewhere in the unit does not affect this route.
        assert_eq!(forwarded(&unit, panicked), Some(primary));
    }
}
