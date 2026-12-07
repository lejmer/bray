use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirBlockId, MirOperand, MirOperationKind, MirPlace, MirStorageId, MirStoreKind, MirTerminatorKind, MirUnit,
};

/// Finds report slots that only receive call outcomes and pass them on before any further
/// call. In a unit whose calls share one local outcome, such a slot can rest in that outcome:
/// a failed call's report is already there, and consuming the slot empties the outcome for
/// the next call.
pub(in crate::translation::unit) fn local_outcome_aliases(
    unit: &MirUnit,
    is_report: impl Fn(bray_symbols::TypeId) -> bool,
) -> BTreeSet<MirStorageId> {
    let whole = |place: &MirPlace| place.projections().is_empty();
    let mut rejected = BTreeSet::new();
    let mut received = BTreeMap::<MirStorageId, Vec<MirBlockId>>::new();

    for block in unit.blocks() {
        for operation in block.operations() {
            let kind = unit.operation(*operation).expect("MIR block retains its operations").kind();

            let consumed = match kind {
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination,
                    value: MirOperand::Move(source),
                } if whole(source) && destination.storage() != source.storage() => Some(source.storage()),
                MirOperationKind::SuppressReport { incident, .. } if whole(incident) => Some(incident.storage()),
                _ => None,
            };

            bray_ir::for_each_operation_storage(kind, |storage| {
                if Some(storage) != consumed {
                    rejected.insert(storage);
                }
            });
        }

        let terminator = block.terminator().kind();

        let receiving: Vec<(MirStorageId, MirBlockId)> = match terminator {
            MirTerminatorKind::CheckCallOutcome { completed, panicked, cancelled, completed_report } => [
                (Some(panicked.report()), panicked.target()),
                (Some(cancelled.report()), cancelled.target()),
                (completed_report.as_ref(), completed.target()),
            ]
            .into_iter()
            .filter_map(|(report, target)| {
                report.filter(|report| whole(report)).map(|report| (report.storage(), target))
            })
            .collect(),
            MirTerminatorKind::TakeCallReport { completed, report } if whole(report) => {
                vec![(report.storage(), completed.target())]
            }
            _ => Vec::new(),
        };

        let receivers: BTreeSet<_> = receiving.iter().map(|(storage, _)| *storage).collect();

        bray_ir::for_each_terminator_storage(terminator, |storage| {
            if !receivers.contains(&storage) {
                rejected.insert(storage);
            }
        });

        for (storage, target) in receiving {
            received.entry(storage).or_default().push(target);
        }
    }

    received
        .into_iter()
        .filter(|(storage, _)| !rejected.contains(storage))
        .filter(|(storage, _)| {
            unit.storage(*storage).is_some_and(|declaration| {
                matches!(declaration.kind(), bray_ir::MirStorageKind::Temporary) && is_report(declaration.ty())
            })
        })
        .filter(|(storage, targets)| targets.iter().all(|target| consumed_before_calls(unit, *target, *storage)))
        .map(|(storage, _)| storage)
        .collect()
}

/// Returns whether every path from `start` consumes `storage` before any operation that may
/// use the local call outcome, without leaving it for a later block to read.
fn consumed_before_calls(unit: &MirUnit, start: MirBlockId, storage: MirStorageId) -> bool {
    let mut pending = vec![start];
    let mut visited = BTreeSet::new();

    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }

        let Some(block) = unit.block(id) else {
            return false;
        };

        let mut consumed = false;

        for operation in block.operations() {
            let kind = unit.operation(*operation).expect("MIR block retains its operations").kind();

            let mut references = false;

            bray_ir::for_each_operation_storage(kind, |referenced| {
                references |= referenced == storage;
            });

            if references {
                consumed = true;

                break;
            }

            let pure = matches!(
                kind,
                MirOperationKind::Store { .. }
                    | MirOperationKind::Borrow { .. }
                    | MirOperationKind::Unary { .. }
                    | MirOperationKind::Binary { .. }
                    | MirOperationKind::Aggregate(_)
                    | MirOperationKind::Construct(_)
                    | MirOperationKind::NumericConversion { .. }
                    | MirOperationKind::SuppressReport { .. }
            );

            if !pure {
                return false;
            }
        }

        if consumed {
            continue;
        }

        let terminator = block.terminator().kind();

        if matches!(
            terminator,
            MirTerminatorKind::CheckCallOutcome { .. } | MirTerminatorKind::TakeCallReport { .. }
        ) {
            return false;
        }

        let mut references = false;

        bray_ir::for_each_terminator_storage(terminator, |referenced| {
            references |= referenced == storage;
        });

        if references {
            return false;
        }

        terminator.for_each_successor(|successor| pending.push(successor));
    }

    true
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirOperationKind, MirRuntimeReference};
    use bray_runtime_interface::RuntimeAbiRole;

    use super::super::fixture::{Fixture, fixture};
    use super::local_outcome_aliases;

    #[test]
    fn call_reports_consumed_before_the_next_call_rest_in_the_local_outcome() {
        let Fixture { builder, entry, report, primary, .. } = fixture();

        let unit = builder.finish(entry);
        let aliases = local_outcome_aliases(&unit, |_| true);

        assert!(aliases.contains(&report.storage()));
        assert!(!aliases.contains(&primary.storage()));
        assert!(local_outcome_aliases(&unit, |_| false).is_empty());
    }

    #[test]
    fn call_reports_waiting_across_a_call_keep_their_own_slot() {
        let Fixture { mut builder, source, entry, cancelled, report, .. } = fixture();
        let runtime = builder.target().runtime_abi();

        builder
            .push_operation(
                cancelled,
                source,
                MirOperationKind::AdmitOutgoing {
                    owner: bray_ir::MirOutgoingOwner::Value(report.ty()),
                    runtime: MirRuntimeReference::new(RuntimeAbiRole::OutgoingAdmission, runtime),
                },
                None,
            )
            .expect("fixture operation must fit its identity space");

        let unit = builder.finish(entry);

        assert!(local_outcome_aliases(&unit, |_| true).is_empty());
    }
}
