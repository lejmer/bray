use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirBlockId, MirCallReportEdge, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirStorageId, MirStoreKind,
    MirTerminatorKind, MirUnit,
};

/// The report storage that every failure propagation of a unit moves to its caller,
/// placed directly in the incoming outcome context.
pub(in crate::translation::unit) struct ResidentReport {
    storage: MirStorageId,
    region: BTreeSet<MirBlockId>,
}

impl ResidentReport {
    pub(in crate::translation::unit) const fn storage(&self) -> MirStorageId {
        self.storage
    }

    /// Returns whether the resident report may hold a value when `block` runs. Calls
    /// there need their own outcome context.
    pub(in crate::translation::unit) fn may_be_live(&self, block: MirBlockId) -> bool {
        self.region.contains(&block)
    }
}

/// Finds a report storage moved by failure propagation that can rest in the incoming
/// outcome. The blocks reachable from its references cover every point where it may
/// hold a report, and none of them may complete normally, so the caller never observes
/// a stale report. An operation that runs nothing uses none of the storages it names.
pub(in crate::translation::unit) fn resident_report(
    unit: &MirUnit,
    is_report: impl Fn(bray_symbols::TypeId) -> bool,
    runs_nothing: impl Fn(MirOperationId) -> bool,
) -> Option<ResidentReport> {
    let mut references = BTreeMap::<MirStorageId, usize>::new();

    for block in unit.blocks() {
        for operation in block.operations().iter().filter(|operation| !runs_nothing(**operation)) {
            bray_ir::for_each_operation_storage(
                unit.operation(*operation).expect("MIR block retains its operations").kind(),
                |storage| *references.entry(storage).or_default() += 1,
            );
        }

        bray_ir::for_each_terminator_storage(block.terminator().kind(), |storage| {
            *references.entry(storage).or_default() += 1;
        });
    }

    let mut candidates: Vec<_> = bray_ir::propagated_slots(unit)?
        .into_iter()
        .filter(|storage| {
            unit.storage(*storage).is_some_and(|declaration| {
                matches!(declaration.kind(), bray_ir::MirStorageKind::Temporary) && is_report(declaration.ty())
            })
        })
        .collect();

    // Other propagated slots reach the caller only where the resident slot owns nothing,
    // so the most used slot rests in the outcome.
    candidates.sort_by_key(|storage| std::cmp::Reverse(references.get(storage).copied()));

    candidates.into_iter().find_map(|storage| {
        resident_region(unit, storage, &runs_nothing).map(|region| ResidentReport { storage, region })
    })
}

fn resident_region(
    unit: &MirUnit,
    storage: MirStorageId,
    runs_nothing: &impl Fn(MirOperationId) -> bool,
) -> Option<BTreeSet<MirBlockId>> {
    let mut pending = Vec::new();

    for (id, block) in unit.blocks_with_ids() {
        let mut references = false;

        for operation in block.operations().iter().filter(|operation| !runs_nothing(**operation)) {
            bray_ir::for_each_operation_storage(
                unit.operation(*operation).expect("MIR block retains its operations").kind(),
                |referenced| references |= referenced == storage,
            );
        }

        let terminator = block.terminator().kind();
        let mut named = 0_usize;

        bray_ir::for_each_terminator_storage(terminator, |referenced| named += usize::from(referenced == storage));

        // A call writes its report on the edges of its failures, so the slot is still free while the call runs.
        if let MirTerminatorKind::CheckCallOutcome { panicked, cancelled, .. } = terminator {
            for edge in [panicked, cancelled] {
                if edge.report().storage() == storage && edge.report().projections().is_empty() {
                    named -= 1;
                    pending.push(edge.target());
                }
            }
        }

        references |= named > 0;

        if references {
            pending.push(id);
        }
    }

    let mut region = BTreeSet::new();

    while let Some(id) = pending.pop() {
        if !region.insert(id) {
            continue;
        }

        let terminator = unit.block(id)?.terminator().kind();

        if matches!(
            terminator,
            MirTerminatorKind::Return { .. }
                | MirTerminatorKind::Suspend { .. }
                | MirTerminatorKind::ForwardRunResult { .. }
        ) {
            return None;
        }

        terminator.for_each_successor(|successor| pending.push(successor));
    }

    Some(region)
}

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
                MirOperationKind::ReportPanic { report, .. } if whole(report) => Some(report.storage()),
                _ => None,
            };

            bray_ir::for_each_operation_storage(kind, |storage| {
                if Some(storage) != consumed {
                    rejected.insert(storage);
                }
            });
        }

        let terminator = block.terminator().kind();

        let edges: Vec<&MirCallReportEdge> = match terminator {
            MirTerminatorKind::CheckCallOutcome { panicked, cancelled, .. } => vec![panicked, cancelled],
            _ => Vec::new(),
        };

        let receiving: Vec<(MirStorageId, MirBlockId)> = edges
            .into_iter()
            .filter(|edge| whole(edge.report()))
            .map(|edge| (edge.report().storage(), edge.target()))
            .collect();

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
                    | MirOperationKind::SliceLength(_)
                    | MirOperationKind::Unary { .. }
                    | MirOperationKind::Binary { .. }
                    | MirOperationKind::Aggregate(_)
                    | MirOperationKind::Construct(_)
                    | MirOperationKind::NumericConversion { .. }
                    | MirOperationKind::SuppressReport { .. }
                    | MirOperationKind::ReportPanic { .. }
            );

            if !pure {
                return false;
            }
        }

        if consumed {
            continue;
        }

        let terminator = block.terminator().kind();

        if matches!(terminator, MirTerminatorKind::CheckCallOutcome { .. }) {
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
    use bray_ir::{
        MirBlockKind, MirEdge, MirOperand, MirOperationKind, MirPlace, MirRuntimeReference, MirSourceAnchor,
        MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirUnitBuilder,
    };
    use bray_runtime_interface::RuntimeAbiRole;

    use super::super::fixture::{Fixture, constructed, fixture};
    use super::{local_outcome_aliases, resident_report};

    #[test]
    fn the_propagated_report_rests_in_the_outcome_while_it_may_be_live() {
        let Fixture { builder, entry, completed, panicked, primary, .. } = fixture();

        let unit = builder.finish(entry);
        let resident = resident_report(&unit, |_| true, |_| false).expect("the panic route propagates one slot");

        assert_eq!(resident.storage(), primary.storage());
        assert!(resident.may_be_live(panicked));
        assert!(!resident.may_be_live(entry));
        assert!(!resident.may_be_live(completed));
    }

    #[test]
    fn a_slot_is_free_while_the_call_that_fills_it_runs() {
        let Fixture { builder, entry, completed, panicked, .. } = fixture();

        // The call now writes its report directly into the slot that leaves the body.
        let unit = bray_ir::join_moved_slots(
            bray_mir_construction::MirConstructionCapability::obtain(),
            builder.finish(entry),
        )
        .expect("fewer slots must fit the identity space");

        let resident = resident_report(&unit, |_| true, |_| false).expect("the panic route propagates the shared slot");

        assert!(unit.block(panicked).is_some_and(|block| block.operations().is_empty()));
        assert!(!resident.may_be_live(entry));
        assert!(!resident.may_be_live(completed));
        assert!(resident.may_be_live(panicked));
    }

    #[test]
    fn reports_reaching_normal_completion_stay_local() {
        let Fixture { mut builder, source, entry, completed, primary, .. } = fixture();

        let other = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, primary.ty())
            .map(|storage| MirPlace::new(storage, [], primary.ty()))
            .expect("fixture storage must fit its identity space");

        builder
            .push_operation(
                completed,
                source,
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: primary.clone(),
                    value: MirOperand::Move(other),
                },
                None,
            )
            .expect("fixture operation must fit its identity space");

        let unit = builder.finish(entry);

        assert!(resident_report(&unit, |_| true, |_| false).is_none());
        assert!(resident_report(&fixture().builder.finish(entry), |_| false, |_| false).is_none());
    }

    #[test]
    fn a_cleanup_that_runs_nothing_does_not_use_the_slot_it_reports_to() {
        let Fixture { mut builder, source, entry, completed, primary, .. } = fixture();

        let cleanup = builder
            .push_operation(
                completed,
                source,
                MirOperationKind::Cleanup {
                    collection: None,
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    place: primary,
                },
                None,
            )
            .expect("fixture operation must fit its identity space")
            .operation();

        let unit = builder.finish(entry);

        assert!(resident_report(&unit, |_| true, |_| false).is_none());
        assert!(resident_report(&unit, |_| true, |operation| operation == cleanup).is_some());
    }

    /// Adds a cancellation that propagates a report carried by a block parameter.
    fn carried_cancellation(carried: impl FnOnce(&mut MirUnitBuilder, MirPlace) -> MirOperand) -> (MirUnit, MirPlace) {
        let Fixture { mut builder, source, entry, primary, .. } = fixture();
        let resident = primary.clone();

        let [carrier, propagation] = std::array::from_fn(|_| {
            builder
                .push_block(source.clone(), MirBlockKind::Ordinary)
                .expect("fixture block must fit its identity space")
        });

        let parameter = builder
            .push_block_parameter(propagation, source.clone(), primary.ty())
            .expect("fixture parameter must fit its identity space");

        let argument = carried(&mut builder, primary);

        builder.set_terminator(
            carrier,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(propagation, [argument])),
        );

        let runtime = builder.target().runtime_abi();

        builder.set_terminator(
            propagation,
            source,
            MirTerminatorKind::PropagateCancellation {
                report: MirOperand::Value(parameter),
                runtime: MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, runtime),
            },
        );

        (builder.finish(entry), resident)
    }

    #[test]
    fn carried_empty_reports_do_not_compete_for_residency() {
        let (unit, _) = carried_cancellation(|_, primary| MirOperand::Immediate {
            value: bray_ir::MirImmediateValue::EmptyPanicReport,
            ty: primary.ty(),
        });

        assert!(resident_report(&unit, |_| true, |_| false).is_some());
    }

    #[test]
    fn carried_reports_from_another_slot_leave_the_main_slot_resident() {
        let (unit, primary) = carried_cancellation(|builder, primary| {
            let source = MirSourceAnchor::from(bray_testing::test_bound_unit(612).key().source());

            let other = builder
                .push_storage(source, MirStorageKind::Temporary, primary.ty())
                .expect("fixture storage must fit its identity space");

            MirOperand::Move(MirPlace::new(other, [], primary.ty()))
        });

        let resident = resident_report(&unit, |_| true, |_| false).expect("the panic slot can rest in the outcome");

        assert_eq!(resident.storage(), primary.storage());
    }

    #[test]
    fn fresh_panics_do_not_compete_for_residency() {
        let (unit, _, _, primary) = constructed(|builder, block, report, _| {
            let source = MirSourceAnchor::from(bray_testing::test_bound_unit(612).key().source());
            let runtime = builder.target().runtime_abi();

            builder.set_terminator(
                block,
                source,
                MirTerminatorKind::PropagatePanic {
                    report,
                    runtime: MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, runtime),
                },
            );
        });

        let resident = resident_report(&unit, |_| true, |_| false).expect("the panic slot can rest in the outcome");

        assert_eq!(resident.storage(), primary.storage());
    }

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
